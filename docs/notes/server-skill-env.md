# `crates/server/src/tools/skill_env.rs`

## module doc

One session's skill set and the uv environment built from it, on every device that runs
one of its skills. A skill call runs on the machine its package path names (SPEC's
`## Skill`); the set is what makes every skill the session can open reachable there with
the same dependencies, so a call does not care which machine its package is on. See
`server-tools-skill.md` for the call itself.

## One walk, one set

`session_skills` is the walk `ls_skill` prints: `skill::imported` (the session's rows),
then `skill::installed_in` (project layer on the session's machine, this home's harness
layer, this machine's general layer), each name kept once with the first row winning --
`installed_in`'s own precedence. A call resolves its row from that list and hands the
same list to `prepare`, so the set root and the call cannot disagree about which skills
exist.

## The set root

`<device root>/skill-set/<key>/`, where `<key>` is FNV-16 of the session name, and the
device root is this machine's home or `<peer home>/.gongga`:

| entry | what it is |
| --- | --- |
| `gongga/` | a copy of the content's Python runtime (`ship/skills/gongga`): `*.py`, `pyproject.toml`, `uv.lock` |
| `ptc/` | a copy of the content's PTC project (`ship/skills/ptc`), the same files |
| `<name>/` | a copy of one package skill the session can open |
| `.gongga-skill-set.json` | the manifest: the runtime hash and, per copy, its name, content hash, origin and marker digest |

The two runtime directories are seeded first because `ptc/pyproject.toml` names
`gongga = { path = "../gongga", editable = true }`: a skill copy placed one level under
the set root resolves the same relative path, so the runtime has to be `gongga/` and
`ptc/` beside it or the env install resolves nothing. A runtime-owned skill (a local
origin equal to `ship::python(home)` or `ship::ptc(home)`) is not copied again; a skill
of another origin whose directory is named `gongga` or `ptc` gets a `-<fnv8>` suffix, as
does a duplicate directory basename, because the kernel imports by directory name and
the runtime's two directories are not a skill's to shadow.

## What makes a build stale

`sources` reads each non-runtime package skill's origin: its `__init__.py` through the
space that owns it, and the digest of `pyproject.toml` / `uv.lock` (a skill is a project
when either exists; the content script decides that again from the copied files). The
cache key is `(device tag, session key, markers hash)`, where the markers hash covers
the runtime hash and every copy's directory name and marker digest -- so a changed
runtime file or dependency file misses the cache, and a call with `full = false` answers
from it after a stat that the interpreter and `<set root>/gongga/gongga_skill.py` are
still there.

`prepare` is one `tokio::sync::Mutex` across the process: the content script writes one
selection file per device root, and two sessions building at once would race over it.

## Sync

`sync` reads the manifest (absent or unparsable is an empty one, which makes everything
changed), rewrites `gongga/` and `ptc/` and every skill whose content hash or marker
digest differs, removes the copies a session no longer reaches, and writes the manifest
last -- an interrupted sync is retried, never believed. A changed copy is removed and
written whole (`Space::write_bytes`, atomic per file) so a removed file does not linger.
The tree is read through the origin's `Space` (so a peer skill is copied from the peer),
skipping `.venv`, `__pycache__`, `.git` and `node_modules`, and a directory already read
is not read again -- a link that loops back is one visit. A manifest key that is not a
plain directory name is never removed: the root belongs to one session.

`full = true` (the PTC kernel start) always syncs; `full = false` (a skill call) syncs
only when the cache has no verified entry. A skill call runs the package from its origin
directory (`skill::request_at`), so an edit there is live either way; the set root's copy
is what the uv environment installs editable and what the PTC kernel imports, and a new
kernel start picks up a synced copy.

## The environment

`build` runs the content's own script: `<uv> run --no-project python
<set root>/ptc/gongga_ptc_env.py --project <set root>/ptc --skills <set root>` with
`GONGGA_HOME` and `GONGGA_AGENTS_HOME` both the device root and `GONGGA_UV` the uv to
call. `GONGGA_UV` names the uv the content script calls; the runner also puts that
program's directory first on every child's `PATH`. `GONGGA_AGENTS_HOME=<device root>`
keeps the script's own machine-root scan out of the union: the root has no `skills/`,
and a duplicate of the same project at another path is a resolution uv refuses. The
local uv and a peer's are the same find-or-fetch in `crate::uv`: `config::detect_uv`
answers the path the startup warm put in `<home>/bin/uv(.exe)`, or PATH's own; a
peer's `Space::uv` answers `<peer home>/.gongga/bin/uv(.exe)` or PATH's own. stdout's
last non-empty line is the environment path; the interpreter is
`<env>/Scripts/python.exe` or `<env>/bin/python`.

On a peer, `prepare` also writes the `gongga-cli` pair into `<device root>/bin`: the
same shim text as this home's `bin` (one builder), rooted in `<set root>/gongga` through
`GONGGA_SKILL_LIB`; `GONGGA_CLI` names it to a peer skill and its PTC kernel.

The content script keeps its own guarantees: an immutable generation per fingerprint,
the selection moved only after installation succeeds, the union installed in one
resolver so a conflict is reported for every project rather than a silent subset, and
per-skill failures recorded in `<env>/gongga-ptc-unavailable.json`. A fingerprint that
already has a generation is reused, so two sessions flipping the shared selection do not
build copies beside each other.

## The PTC kernel

`ptc_kernel` builds the set with `full = true` on the machine `cwd` named and answers
the program a channel starts as: the environment's interpreter, `-u -m gongga_repl`, and
the environment that names `<set root>` as `GONGGA_PTC_SKILLS` and the environment as
`UV_PROJECT_ENVIRONMENT` (which is how `gongga_repl.py` finds the install failures
file). On this machine the environment is the session's own plus that; on a peer it is
only `GONGGA_PTC_SKILLS`, `GONGGA_AGENTS_HOME=<device root>` (its `skills/` does not
exist, so the kernel imports from the set root alone), `GONGGA_SESSION`,
`GONGGA_HTTP`/`GONGGA_KEY` (the runner's loopback HTTP door, as for a peer skill call),
`GONGGA_SKILL_LIB=<set root>/gongga`, `GONGGA_CLI=<device root>/bin/gongga-cli` and
`UV_PROJECT_ENVIRONMENT` -- no home or this server's key crosses, and
`gongga.connect()` on a peer reaches this server through the door.
