# `crates/skill/src/package.rs`

## module doc

A skill runs as one thing: a Python package, and this home's contract. A skill has no second
form -- there is no declared entry, no extension table, no `#!` line to read -- because SPEC
gives the model one door, a call's `skill` field, and a Python call is what that door runs. The command
layer has no door either: `gongga-cli` passes server commands, and a skill is reached by
a call that states `skill` and by nothing else.

Four functions and a struct, and the split is the caller's: `is_package` answers whether this
directory is one (the server refuses before it builds anything else), `package_of` answers what
starts it, `request` writes the line that start reads, and `schema_text` reads back what the
publisher generated. Nothing here looks for a program -- that is the caller's half: the
server hands `package_of` the runner and argv its config resolved.

## The package form

The directory holds `__init__.py`, and what to run is *discovered* rather than declared. Its
public API is its **functions**: whatever global scope holds under a name that does not start
with `_`. `__all__` is not a second spelling of that -- `SKILL.md` is where the functions are
described, and a file that hid one would be answering the same question twice. A call names
one: `name` in a call that states `skill`. `args` is that function's **keyword arguments**,
an object -- not positional words, and not flags, because the request already has a shape. What
the function answers is the answer: `None`, a string, an exit code, or a structure printed as
JSON.

There is no `metadata.entry` to keep in step with a file name, no interpreter table to consult
(it is Python), and no path spelling to get wrong. A function that cannot be filled is refused
with its signature rather than a traceback, so a wrong call reads like a diagnosis.

## Package

`python` is the runner the caller resolved, `args` are the words before the contract,
and `contract` is this home's `ship/skills/gongga/gongga_skill.py`. With the
default configuration, a target skill that has `pyproject.toml` runs in that
skill's uv project; a target without one uses the shared runtime project. An
explicit `[tools.python]` runner keeps its own argv. `package_of` refuses a home
with no mapped Python directory, no contract there, and no runner -- each naming
the thing to install or point at, because none of the three is a skill's fault.

## The request, and where the contract lives

A package's process is `uv run --project <target skill> python <home>/ship/skills/gongga/gongga_skill.py`
when the target has a project, and `uv run --project <home>/ship/skills/gongga python <contract>`
otherwise. The call arrives as one JSON line on stdin. Each project's environment
is its own `.venv`, which the content repository ignores.

    {"skill": "<skill directory, absolute>", "function": "<name>", "args": {...}}

It used to be `python -c "<the whole contract>" <dir> <argv...>`, and that is what this shape
replaced: the source was a command-line payload, which is a thing Windows caps (a request
holding a whole `SessionConfig` is not a shell's business), a thing every process listing can
read, and a thing that made the contract impossible to change without a rebuild.
`skill::request` writes the line, so no caller can spell the same bytes differently.
`skill::request_at` writes the same line for a directory already spelled for the machine
that owns it: a peer's path travels as that machine's string, never through a local
`PathBuf`. A peer package uses the same contract and client copied from this home into
the session's set root, `<peer home>/.gongga/skill-set/<key>/gongga/`;
`docs/notes/server-tools-skill.md` states the runner and the environment, and
`docs/notes/server-skill-env.md` the set root itself.

The contract file itself is the content repository's `ship/skills/gongga/gongga_skill.py`, read
in place -- so editing it takes a content push, not a `cargo build`.
`crates/skill` carries no copy: an `include_str!` of it would be a second answer to "what does
this contract say", and the copy in the binary is the one nobody can edit.

## What a package's process is given

`GONGGA_SKILL_LIB`, `GONGGA_SKILL` and the named session's own environment
(`SessionHandle::env`): the first puts the session skill set's `gongga/` copy --
`gongga_skill.py` and `gongga.py` -- on `sys.path` for the package's own imports, the second
is the skill's own name -- what its state namespace is built from (`skill/<name>`, see
`server-state.md`) -- and the third makes `import gongga` reach *this* server as *this*
session. Without the third a skill written in Python would have to shell out to
`gongga-cli` for every command, and its `$GONGGA_SESSION` would be the launcher's, not the
session the call named.

## `schema.json`: what the publisher generates

The package's directory holds one more file, and a reader never derives it again: what the
functions take, as JSON Schema, generated from the signatures by the *publisher* -- the
content repository's `ship/skills/gongga/schemas.py`, which `scripts/ship.sh` runs before it commits and
checks with `--check` before it publishes. Every reader trusts the file: the catalog reads it
(`skill_commands::rows`) for a client to complete from, and the prompt plan appends its bytes to the
skill's own prose. So one API has one document, and a signature that moved without the file
regenerated is caught by `--check`, not by a disagreement between two readings.

Each function entry also carries `unescape`: one JSON Pointer in its tool-facing answer
to append below the JSON. The generator writes `/message` for every function, and a
package declares a narrower field with the module global `RESULT_UNESCAPE`, a mapping
from a public function name to an absolute JSON Pointer. The default accepts every
answer: `/message` only replaces a top-level string; an object or array is untouched.

Each function's arguments carry the publisher's SPEC type beside JSON Schema's own: `type`
is what a model reads (`string`, `boolean`, `object`), `x-type` is SPEC's spelling
(`Session`, `SessionPath`, `path`, `list[Cmd]`, `"all" | "read" | "chat"`), `enum` states a
literal union's values (on `items` for a list's elements), and `x-hint` carries the value
placeholder of an `Annotated[str, "provider/model"]` parameter. The server derives an
argument's sticky kind and completion source from the type alone (`protocol::argtype`),
and its hint from `x-hint` first; none of those live anywhere else.

Each function also states `harness_control`, default `true`. A package declares exceptions
with a module global mapping, for example `HARNESS_CONTROL = {"read": False}`. The publisher
writes the resolved boolean beside every function. A restricted session
(`harness_control=false`) may call a function marked `false`; a function marked `true` is
refused before the package starts. If a safe function names another `session` outside the
caller namespace, the namespace guard still refuses it. A function with a `session` parameter uses that
namespace path as its permission boundary: a target inside the caller namespace is
allowed even when the function's static default is `true`; a target outside is refused.

# Invariant

Read, never re-derived. Nothing in this crate runs a package to learn its arguments: a second
reading would disagree with the first exactly where the operator is typing, and the file's
absence is reported as a reason (`schema_text`'s error) rather than guessed around. A skill that
is not a package has no schema, which is what a skill with no functions is.
