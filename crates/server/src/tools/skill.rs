//! Running a skill: a package's request on stdin, else a refusal.
//!
//! See `docs/notes/server-tools-skill.md`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::session::Machine;
use crate::space::Space;
use crate::tools::words;
use crate::tools::{ToolContext, ToolOutcome};

/// How one skill is started: the interpreter, the home's import, and the run's bounds.
pub struct Skills {
    /// The runner a package runs under, as the config resolved it.
    pub python: Option<PathBuf>,
    /// Arguments before the contract, defaulting to the shared runtime's uv project.
    pub args: Vec<String>,
    /// Whether a target skill's own project selects the default environment.
    pub skill_projects: bool,
    /// The shared Python runtime: the package contract and client live there.
    pub lib: Option<PathBuf>,
    pub timeout: Duration,
}

impl Skills {
    /// The leading arguments for one target skill.
    ///
    /// # Invariant
    ///
    /// A default runner uses the target skill's project when it has one, so a skill's
    /// declared dependencies are the environment its package imports. An explicit
    /// `[tools.python]` runner keeps its own argv.
    pub fn args_for(&self, directory: &Path) -> Vec<String> {
        if self.skill_projects && directory.join("pyproject.toml").is_file() {
            vec![
                "run".to_string(),
                "--project".to_string(),
                directory.display().to_string(),
                "python".to_string(),
            ]
        } else {
            self.args.clone()
        }
    }

    /// Runs one skill the session walk found, on the machine its path names.
    ///
    /// # Invariant
    ///
    /// The package is checked where it lives and runs in the interpreter of the skill
    /// set built there, from its own directory, so an edit to it is live for the next
    /// call. A path that is not a package is refused before a process starts.
    pub(crate) async fn run_found(
        &self,
        space: &Space,
        found: &Found,
        function: &str,
        args: &Value,
        ctx: &ToolContext,
        skills: &[Found],
    ) -> ToolOutcome {
        let (machine, plain) = match crate::space::machine_of(&found.dir) {
            Some((name, plain)) => (name, plain),
            None => (None, found.dir.as_str()),
        };
        let plain = plain.trim_end_matches(['/', '\\']);
        let package = match space.is_local() {
            true => ::skill::is_package(Path::new(plain)),
            false => match space.stat(&join_path(plain, "__init__.py")).await {
                Some(file) => file.exists && file.is_file,
                None => {
                    return ToolOutcome::err(format!(
                        "could not ask {} about {plain}: the peer did not answer",
                        space.describe()
                    ));
                }
            },
        };
        if !package {
            return ToolOutcome::err(refusal_text(&found.name, &found.path));
        }
        let arguments = match arguments_of(args) {
            Ok(arguments) => arguments,
            Err(outcome) => return outcome,
        };
        let prepared = match crate::tools::skill_env::prepare(
            &ctx.sessions,
            &ctx.home,
            &ctx.session,
            skills,
            machine,
            false,
            false,
            self.timeout,
        )
        .await
        {
            Ok((prepared, _seeded)) => prepared,
            Err(why) => return ToolOutcome::err(why),
        };
        let contract = format!("{}/gongga_skill.py", prepared.gongga);
        let request = ::skill::request_at(plain, function, &arguments);
        // The peer's loopback HTTP door is how a peer skill reaches this server.
        let door = match space.is_local() {
            true => None,
            false => match prepared.device.space.http_door().await {
                Ok(door) => Some(door),
                Err(why) => return ToolOutcome::err(why.to_string()),
            },
        };
        // The contract is the skill set's copy; locally community packages stay importable.
        let mut env: Vec<(String, String)> = match space.is_local() {
            true => {
                let mut env = ctx.env.clone();
                env.retain(|(name, _)| name != "PYTHONPATH");
                env.push((
                    "PYTHONPATH".to_string(),
                    crate::agents::Roots::of().community.display().to_string(),
                ));
                env
            }
            false => {
                let mut env = vec![("PYTHONPATH".to_string(), prepared.gongga.clone())];
                if let Some(door) = door {
                    env.push(("GONGGA_HTTP".to_string(), door.endpoint));
                    env.push(("GONGGA_KEY".to_string(), door.key));
                }
                env.push(("GONGGA_CLI".to_string(), prepared.gongga_cli()));
                env
            }
        };
        env.retain(|(name, _)| name != "GONGGA_SKILL_LIB" && name != "GONGGA_SKILL");
        env.push(("GONGGA_SKILL_LIB".to_string(), prepared.gongga.clone()));
        // Which skill is running: a state namespace is `skill/<name>` and a package cannot guess it.
        env.push(("GONGGA_SKILL".to_string(), found.name.clone()));
        if !space.is_local()
            && let Some((_, session)) = ctx.env.iter().find(|(name, _)| name == "GONGGA_SESSION")
        {
            env.push(("GONGGA_SESSION".to_string(), session.clone()));
        }
        let cwd = match space.is_local() {
            true => ctx.dir(Machine::Local),
            false => match ctx.remote.as_deref() == space.name() {
                true => ctx.cwd.clone(),
                false => PathBuf::new(),
            },
        };
        let (stdout, stderr, code) = match space.is_local() {
            true => match words::run(
                Path::new(&prepared.python),
                std::slice::from_ref(&contract),
                Some(&request),
                &cwd,
                &env,
                self.timeout,
            )
            .await
            {
                Ok(outcome) => (outcome.stdout, outcome.stderr, outcome.code),
                Err(why) => return ToolOutcome::err(why),
            },
            false => match space
                .run_remote(
                    &cwd,
                    &prepared.python,
                    std::slice::from_ref(&contract),
                    Some(request.into_bytes()),
                    &env,
                    Some(self.timeout),
                )
                .await
            {
                Ok(run) => (
                    String::from_utf8_lossy(&run.stdout).into_owned(),
                    String::from_utf8_lossy(&run.stderr).into_owned(),
                    run.exit.unwrap_or(-1),
                ),
                Err(why) => return ToolOutcome::err(why),
            },
        };
        report(stdout, stderr, code)
    }
}

/// The schema a skill publishes, read on the machine its package lives on.
pub(crate) async fn schema_in(space: &Space, directory: &str) -> Option<Value> {
    let bytes = space
        .read_bytes(&join_path(directory, "schema.json"))
        .await?;
    serde_json::from_slice(&bytes).ok()
}

fn join_path(directory: &str, name: &str) -> String {
    format!("{}/{}", directory.trim_end_matches(['/', '\\']), name)
}

fn arguments_of(args: &Value) -> Result<Value, ToolOutcome> {
    match args {
        Value::Object(table) => Ok(Value::Object(table.clone())),
        Value::Null => Ok(Value::Object(serde_json::Map::new())),
        other => Err(ToolOutcome::err(format!(
            "a package's function takes named arguments: `args` is an object, \
             and this is {}",
            crate::tools::json_type(other)
        ))),
    }
}

fn report(stdout: String, stderr: String, code: i32) -> ToolOutcome {
    let mut text = stdout;
    if !stderr.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    // The skill's exit code is this call's, and a successful answer is one document.
    let report = if code == 0 {
        text
    } else if text.is_empty() {
        format!("[exit status {code}]")
    } else {
        format!(
            "{text}
[exit status {code}]"
        )
    };
    ToolOutcome::of(crate::tools::document(report), code == 0)
}

/// The one sentence a skill that is not a package gets.
///
/// # Invariant
///
/// One shape, one answer, and it is not about a file being missing: the sentence names the
/// change that makes the skill callable -- a package, whose public functions are the names
/// a skill call takes -- which is what a model can act on. An implementation that is not
/// Python goes inside one of those functions, because a skill has no other door.
fn refusal_text(name: &str, path: &str) -> String {
    format!(
        "{name} runs only as a Python call: make it a package -- a directory holding \
         `__init__.py`, whose public functions are the names a skill call takes (SPEC's \
         `## Skill`) -- and put an implementation that is not Python inside one of those \
         functions. {path} is the prose that describes it."
    )
}

/// A path a stored row keeps: the machine that holds it always stated.
///
/// # Invariant
///
/// One spelling for storage, and it is [`crate::space::landed`]'s: the machine is named
/// even when it is this one, so a later read cannot land the path elsewhere.
/// [`crate::space::shown`] is what a session reads.
pub fn spelled(machine: Option<&str>, path: &str) -> String {
    crate::space::landed(machine, path)
}

/// A skill this build found, and the directory it lives in.
///
/// # Invariant
///
/// `path` and `dir` are spelled for the session the walk was made for
/// ([`crate::space::shown`]): bare from this machine when it stands here,
/// `remote://local/...` when it stands on a peer, and `remote://<peer>/...` for a peer's
/// own. A body is read by that spelling and a row reports it as the session sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub description: String,
    pub path: String,
    /// The directory holding `SKILL.md`, spelled the same way.
    pub dir: String,
    pub bucket: String,
}

/// One skill a session imported: the name it answers to and the directory it lives in.
///
/// # Invariant
///
/// `path` is the directory holding `SKILL.md`, spelled for the machine that holds it
/// (a `remote://` prefix when it is a peer's), exactly as `import_skill` stored it.
/// The stored `name` is the whole address: a header re-read at walk time must not
/// rename what a call already spells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    pub name: String,
    pub path: String,
}

/// The imports a session row stores, parsed from its JSON array; anything else is none.
///
/// # Invariant
///
/// The row was written by `import_skill` as one JSON array of `{name, path}` objects;
/// a row that is not one is read as no imports, never as a panic or a guess.
pub fn imports_of(raw: Option<&str>) -> Vec<Imported> {
    let Some(text) = raw else {
        return Vec::new();
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            Some(Imported {
                name: item.get("name")?.as_str()?.to_string(),
                path: item.get("path")?.as_str()?.to_string(),
            })
        })
        .collect()
}

/// The JSON array [`imports_of`] reads back: one `{name, path}` object per import.
///
/// # Invariant
///
/// One spell for the row, written here and read there, so the store and the walk
/// cannot drift apart.
pub fn imports_json(imports: &[Imported]) -> String {
    Value::Array(
        imports
            .iter()
            .map(|import| json!({"name": import.name, "path": import.path}))
            .collect(),
    )
    .to_string()
}

/// The session layer: every import whose `SKILL.md` can be read, as a row.
///
/// # Invariant
///
/// An import is one skill directory, not a root: one read, no walk. The machine is the
/// path's own word; a name this server cannot configure is skipped with a warning, never
/// quietly this machine's (SPEC `## Path`). An unreadable import is no row, and the
/// stored import stays. The row is spelled for `reader`, the session, not the machine
/// that stores it.
pub async fn imported(
    sessions: &crate::session::SessionManager,
    session: &str,
    reader: &Space,
) -> Vec<Found> {
    let mut out = Vec::new();
    for import in imports_of(sessions.skill_imports(session).as_deref()) {
        let (machine, plain) = match crate::space::machine_of(&import.path) {
            Some((name, plain)) => (name.map(str::to_string), plain.to_string()),
            None => (None, import.path.clone()),
        };
        let space = match sessions.space_on(machine.as_deref()) {
            Ok(space) => space,
            Err(why) => {
                tracing::warn!(
                    skill = %import.name,
                    path = %import.path,
                    "an import names a machine this server cannot reach; skipped: {why:#}"
                );
                continue;
            }
        };
        let dir = plain.trim_end_matches(['/', '\\']);
        let skill_file = format!("{dir}/SKILL.md");
        let Some(bytes) = space.read_bytes(&skill_file).await else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let declared = ::skill::declared_of(&text, dir);
        out.push(Found {
            name: import.name,
            description: declared.1,
            path: crate::space::shown(reader, space.name(), &skill_file),
            dir: crate::space::shown(reader, space.name(), dir),
            bucket: skill::Bucket::Session.as_str().to_string(),
        });
    }
    out
}

/// Every skill a session standing on `machine`'s machine in `cwd` can open.
///
/// # Invariant
///
/// One walk, shared with the command layer and `@skill(...)`: a name this lists is a
/// name a skill call takes. Imports come first and shadow an installed name in this
/// session only; then the project layer on `machine`, then this server's home and
/// machine layers. `reader` is the session the rows are spelled for.
/// See `docs/notes/server-tools-skill.md`.
pub async fn installed_in(
    machine: &crate::space::Space,
    reader: &crate::space::Space,
    cwd: &Path,
    imports: &[Found],
) -> Vec<Found> {
    let mut out: Vec<Found> = imports.to_vec();
    // The project layer first: the most specific, and the session's own checkout,
    // which may be a peer's.
    let project = machine.spell(cwd, ".agents/skills");
    out.extend(read_layer(machine, reader, &project, skill::Bucket::Project.as_str()).await);
    // Read here, whatever machine the session works on; the row says so for the reader.
    let here = crate::space::Space::local();
    let roots = crate::ship::roots();
    for (dir, bucket) in [
        (crate::ship::skills(&roots.home), skill::Bucket::Harness),
        (roots.machine.join("skills"), skill::Bucket::General),
    ] {
        let spelled = dir.to_string_lossy().into_owned();
        out.extend(read_layer(&here, reader, &spelled, bucket.as_str()).await);
    }
    out
}

/// The skills under one layer's directory, at any depth, sorted by directory.
///
/// # Invariant
///
/// A directory holding `SKILL.md` is a skill and the walk goes on inside it (a sub-skill
/// lives in its own directory). A header naming none is named by its path from the
/// layer's root, as `skill::Roots::all` does. A directory already read is not read again,
/// so a looping link is one visit. `holder` is where it is read; `reader` is who it is
/// spelled for.
async fn read_layer(
    holder: &crate::space::Space,
    reader: &crate::space::Space,
    dir: &str,
    bucket: &str,
) -> Vec<Found> {
    let mut out = Vec::new();
    let mut visited: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut pending: Vec<(String, String)> = vec![(dir.to_string(), String::new())];
    while let Some((at, relative)) = pending.pop() {
        let Some((read, entries)) = holder.list(&at).await else {
            continue;
        };
        if !visited.insert(read.clone()) {
            continue;
        }
        let root = read.trim_end_matches(['/', '\\']);
        for entry in entries.iter().filter(|entry| entry.is_dir) {
            let here = format!("{root}/{}", entry.name);
            let named = match relative.is_empty() {
                true => entry.name.clone(),
                false => format!("{relative}/{}", entry.name),
            };
            let skill_file = format!("{here}/SKILL.md");
            if let Some(bytes) = holder.read_bytes(&skill_file).await
                && let Ok(text) = String::from_utf8(bytes)
            {
                let declared = ::skill::declared_of(&text, &named);
                out.push(Found {
                    name: declared.0,
                    description: declared.1,
                    path: crate::space::shown(reader, holder.name(), &skill_file),
                    dir: crate::space::shown(reader, holder.name(), &here),
                    bucket: bucket.to_string(),
                });
            }
            pending.push((here, named));
        }
    }
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    out
}

/// The one skill `name` opens, on the machine `machine` is, in the checkout `cwd`.
///
/// # Invariant
///
/// The precedence is `Bucket::ALL`: a session's import beats the checkout's own skill,
/// which beats this home's, which beats the machine's, and a name in two layers is the
/// first one read. `reader` is the session the row is spelled for, as in
/// [`installed_in`].
pub async fn find(
    machine: &crate::space::Space,
    reader: &crate::space::Space,
    cwd: &Path,
    name: &str,
    imports: &[Found],
) -> Option<Found> {
    installed_in(machine, reader, cwd, imports)
        .await
        .into_iter()
        .find(|skill| skill.name == name)
}

/// The same three roots, for a caller with no session to stand in a project root.
pub fn roots(project: Option<&Path>) -> skill::Roots {
    let roots = crate::ship::roots();
    skill::Roots::new(
        project.map(|cwd| cwd.join(".agents").join("skills")),
        // The content's own tree in the checkout: the files a home reads, not copies.
        crate::ship::skills(&roots.home),
        Some(roots.machine.join("skills")),
    )
}

/// One row: what to call it, which layer holds it, what it is for, and what to open.
///
/// # Invariant
///
/// `name` is the whole address and the only thing a call spells: `ls_skill` filters a
/// `path` against it and a skill call hands it back unchanged, so the row a reader copies
/// is the word the call takes. `bucket` stands beside it, so a row says where a skill
/// came from without the call having to spell it.
pub(crate) fn found_row(skill: &Found) -> Value {
    json!({
        "name": skill.name,
        "description": skill.description,
        "path": skill.path,
        "bucket": skill.bucket,
    })
}
