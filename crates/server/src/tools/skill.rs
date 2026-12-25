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
use skill::Skill;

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

    /// Runs one installed skill as `ctx`'s session, with `cmd` as its call.
    ///
    /// # Invariant
    ///
    /// One form, one door: a skill is a Python package, and its call is one JSON line on its
    /// stdin. A directory without `__init__.py` is refused before a process starts, because
    /// SPEC makes every skill the model calls a Python call: there is no second form for a
    /// script to be, and no shell door that would run one.
    pub async fn run(
        &self,
        skill: &Skill,
        function: &str,
        args: &Value,
        ctx: &ToolContext,
    ) -> ToolOutcome {
        if !::skill::is_package(skill.dir()) {
            return ToolOutcome::err(refusal(skill));
        }
        let leading = self.args_for(skill.dir());
        let package =
            match ::skill::package_of(self.python.as_deref(), &leading, self.lib.as_deref()) {
                Ok(package) => package,
                Err(why) => return ToolOutcome::err(why),
            };
        // The contract and the package are this machine's files, whatever machine the
        // session works on.
        let at = ctx.dir(Machine::Local);
        // The package form's second half: a skill's Python imports the contract.
        let mut env: Vec<(String, String)> = ctx.env.clone();
        // Skill packages may import community Python packages; shells do not inherit this path.
        env.retain(|(name, _)| name != "PYTHONPATH");
        env.push((
            "PYTHONPATH".to_string(),
            crate::agents::Roots::of().community.display().to_string(),
        ));
        if let Some(lib) = self.lib.as_deref() {
            env.push((
                "GONGGA_SKILL_LIB".to_string(),
                lib.to_string_lossy().into_owned(),
            ));
        }
        // Which skill is running: a state namespace is `skill/<name>` and a package cannot guess it.
        env.push(("GONGGA_SKILL".to_string(), skill.name.clone()));
        // A function's arguments are keyword arguments: a call has a shape, not position.
        let arguments = match arguments_of(args) {
            Ok(arguments) => arguments,
            Err(outcome) => return outcome,
        };
        let request = ::skill::request(skill.dir(), function, &arguments);
        // The contract is the interpreter's one word: the call itself arrives on stdin.
        let mut leading = package.args.clone();
        leading.push(package.contract.display().to_string());
        let outcome = match words::run(
            &package.python,
            &leading,
            Some(&request),
            &at,
            &env,
            self.timeout,
        )
        .await
        {
            Ok(outcome) => outcome,
            Err(why) => return ToolOutcome::err(why),
        };
        report(outcome.stdout, outcome.stderr, outcome.code)
    }

    /// Runs one skill the session walk found, on the machine its path names.
    ///
    /// # Invariant
    ///
    /// A local package uses the existing local runner; a peer package runs on that peer
    /// through its `Space`, never on this machine and never with this machine's
    /// environment. The path's machine decides, not the session's.
    pub(crate) async fn run_found(
        &self,
        space: &Space,
        found: &Found,
        function: &str,
        args: &Value,
        ctx: &ToolContext,
    ) -> ToolOutcome {
        let plain = crate::space::machine_of(&found.dir)
            .map(|(_, plain)| plain)
            .unwrap_or(found.dir.as_str());
        if space.is_local() {
            let skill = Skill {
                name: found.name.clone(),
                description: found.description.clone(),
                path: PathBuf::from(plain).join("SKILL.md"),
                bucket: bucket_of(&found.bucket),
            };
            return self.run(&skill, function, args, ctx).await;
        }
        self.run_remote(space, found, plain, function, args, ctx)
            .await
    }

    /// One skill package on a peer: place the runtime there, then answer as locally.
    async fn run_remote(
        &self,
        space: &Space,
        found: &Found,
        directory: &str,
        function: &str,
        args: &Value,
        ctx: &ToolContext,
    ) -> ToolOutcome {
        let init = join_path(directory, "__init__.py");
        let package = match space.stat(&init).await {
            Some(file) => file.exists && file.is_file,
            None => {
                return ToolOutcome::err(format!(
                    "could not ask {} about {init}: the peer did not answer",
                    space.describe()
                ));
            }
        };
        if !package {
            return ToolOutcome::err(refusal_text(&found.name, &found.path));
        }
        let arguments = match arguments_of(args) {
            Ok(arguments) => arguments,
            Err(outcome) => return outcome,
        };
        let Some(lib) = self.lib.as_deref() else {
            return ToolOutcome::err(
                "this home has no Python runtime directory, so a remote skill has no contract"
                    .to_string(),
            );
        };
        let runtime = match self.ensure_runtime(space, lib).await {
            Ok(runtime) => runtime,
            Err(why) => return ToolOutcome::err(why),
        };
        let project = space
            .stat(&join_path(directory, "pyproject.toml"))
            .await
            .is_some_and(|file| file.exists && file.is_file);
        let uv = match space.uv().await {
            Ok(uv) => uv,
            Err(why) => {
                return ToolOutcome::err(format!(
                    "could not find uv on {} to run {}.{}: {why}",
                    space.describe(),
                    found.name,
                    function
                ));
            }
        };
        let contract = join_path(&runtime, "gongga_skill.py");
        let mut leading = vec!["run".to_string()];
        if project {
            leading.push("--project".to_string());
            leading.push(directory.to_string());
        } else {
            leading.push("--no-project".to_string());
        }
        leading.push("python".to_string());
        leading.push(contract);
        let request = ::skill::request_at(directory, function, &arguments);
        let mut env = vec![
            ("GONGGA_SKILL_LIB".to_string(), runtime.clone()),
            ("PYTHONPATH".to_string(), runtime.clone()),
            ("GONGGA_SKILL".to_string(), found.name.clone()),
        ];
        // The session name is the one env fact; nothing from this server's connection crosses.
        if let Some((_, session)) = ctx.env.iter().find(|(name, _)| name == "GONGGA_SESSION") {
            env.push(("GONGGA_SESSION".to_string(), session.clone()));
        }
        let cwd = if ctx.remote.as_deref() == space.name() {
            ctx.cwd.clone()
        } else {
            PathBuf::new()
        };
        let outcome = match space
            .run_remote(
                &cwd,
                &uv,
                &leading,
                Some(request.into_bytes()),
                &env,
                Some(self.timeout),
            )
            .await
        {
            Ok(outcome) => outcome,
            Err(why) => return ToolOutcome::err(why),
        };
        report(
            String::from_utf8_lossy(&outcome.stdout).into_owned(),
            String::from_utf8_lossy(&outcome.stderr).into_owned(),
            outcome.exit.unwrap_or(-1),
        )
    }

    /// Places the shared Python runtime on a peer once per content hash.
    ///
    /// # Invariant
    ///
    /// The same files this machine runs are written under the peer's own home; a
    /// completed marker is written last, so an interrupted placement is retried
    /// rather than treated as a runtime.
    async fn ensure_runtime(&self, space: &Space, lib: &Path) -> Result<String, String> {
        let files = runtime_files(lib)?;
        let key = runtime_key(&files);
        let home = space
            .home()
            .await
            .map_err(|e| format!("could not locate the peer's home for its skill runtime: {e}"))?;
        let root = format!("{}/.gongga/skill/{key}", home.trim_end_matches('/'));
        let ready = join_path(&root, ".ready");
        if let Some(file) = space.stat(&ready).await
            && file.exists
            && file.is_file
        {
            return Ok(root);
        }
        for (name, bytes) in &files {
            let at = join_path(&root, name);
            space
                .write_bytes(&at, bytes, Some(self.timeout))
                .await
                .map_err(|e| format!("could not place {at} on {}: {e}", space.describe()))?;
        }
        space
            .write_bytes(&ready, key.as_bytes(), Some(self.timeout))
            .await
            .map_err(|e| {
                format!(
                    "could not mark the skill runtime on {}: {e}",
                    space.describe()
                )
            })?;
        Ok(root)
    }
}

/// The runtime files a peer needs: the content's Python surface, not its caches.
fn runtime_files(lib: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let entries = std::fs::read_dir(lib)
        .map_err(|e| format!("could not read the Python runtime {}: {e}", lib.display()))?;
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".py") {
            continue;
        }
        let bytes =
            std::fs::read(&path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
        files.push((name, bytes));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    if files.is_empty() {
        return Err(format!(
            "{} holds no Python runtime files for a remote skill",
            lib.display()
        ));
    }
    Ok(files)
}

/// One content key for the exact files a peer receives.
fn runtime_key(files: &[(String, Vec<u8>)]) -> String {
    fn mix(hash: &mut u64, bytes: &[u8]) {
        for byte in bytes {
            *hash ^= u64::from(*byte);
            *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for (name, bytes) in files {
        mix(&mut hash, name.as_bytes());
        mix(&mut hash, &[0]);
        mix(&mut hash, bytes);
        mix(&mut hash, &[0]);
    }
    format!("{hash:016x}")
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
fn refusal(skill: &Skill) -> String {
    refusal_text(&skill.name, &skill.path.display().to_string())
}

fn refusal_text(name: &str, path: &str) -> String {
    format!(
        "{name} runs only as a Python call: make it a package -- a directory holding \
         `__init__.py`, whose public functions are the names a skill call takes (SPEC's \
         `## Skill`) -- and put an implementation that is not Python inside one of those \
         functions. {path} is the prose that describes it."
    )
}

/// A skill this build found, and the directory it lives in.
///
/// # Invariant
///
/// `path` is spelled for the machine the skill is on, and is the string a body is read
/// by and a row reports: a project's skill on a peer is a peer path, not this machine's.
///
/// # Invariant
///
/// One spelling for every door, and it is [`crate::space`]'s: this function writes it and
/// [`crate::space::machine_of`] reads it, so no second copy can drift from the first.
/// See `docs/notes/server-meta.md`.
pub fn spelled(machine: Option<&str>, path: &str) -> String {
    crate::space::landed(machine, path)
}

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
/// An import names one skill directory, not a root: one read each, no walk. The machine
/// is the path's own word; a name this server cannot configure is skipped with a warning,
/// never quietly this machine's (SPEC `## Path`). An unreadable import is no row, but the
/// stored import stays, so a call names it and is refused.
pub async fn imported(sessions: &crate::session::SessionManager, session: &str) -> Vec<Found> {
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
            path: spelled(space.name(), &skill_file),
            dir: spelled(space.name(), dir),
            bucket: skill::Bucket::Session.as_str().to_string(),
        });
    }
    out
}

/// Every skill a session standing on `space`'s machine in `cwd` can open.
///
/// # Invariant
///
/// One walk, shared with the command layer and `@skill(...)`: a name this lists is a
/// name a skill call takes. Imports come first and shadow an installed name in this
/// session only; then the project layer on the session's own machine, then this server's
/// home and machine layers. See `docs/notes/server-tools-skill.md`.
pub async fn installed_in(
    space: &crate::space::Space,
    cwd: &Path,
    imports: &[Found],
) -> Vec<Found> {
    let mut out: Vec<Found> = imports.to_vec();
    // The project layer first: the most specific, and the session's own checkout,
    // which may be a peer's.
    let project = space.spell(cwd, ".agents/skills");
    out.extend(read_layer(space, &project, skill::Bucket::Project.as_str()).await);
    // Read here, whatever machine the session works on.
    let here = crate::space::Space::local();
    let roots = crate::ship::roots();
    for (dir, bucket) in [
        (crate::ship::skills(&roots.home), skill::Bucket::Harness),
        (roots.machine.join("skills"), skill::Bucket::General),
    ] {
        let spelled = dir.to_string_lossy().into_owned();
        out.extend(read_layer(&here, &spelled, bucket.as_str()).await);
    }
    out
}

/// The skills under one layer's directory, at any depth, sorted by directory.
///
/// # Invariant
///
/// A directory holding a `SKILL.md` is a skill, and the walk goes on inside it: a skill
/// may keep a sub-skill in its own directory (`subagent/config`). A skill whose header
/// names none is named by its path from the layer's root, as `skill::Roots::all` does.
/// A directory already read is not read again, so a link that loops back is one visit.
async fn read_layer(space: &crate::space::Space, dir: &str, bucket: &str) -> Vec<Found> {
    let mut out = Vec::new();
    let mut visited: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut pending: Vec<(String, String)> = vec![(dir.to_string(), String::new())];
    while let Some((at, relative)) = pending.pop() {
        let Some((read, entries)) = space.list(&at).await else {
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
            if let Some(bytes) = space.read_bytes(&skill_file).await
                && let Ok(text) = String::from_utf8(bytes)
            {
                let declared = ::skill::declared_of(&text, &named);
                out.push(Found {
                    name: declared.0,
                    description: declared.1,
                    path: spelled(space.name(), &skill_file),
                    dir: spelled(space.name(), &here),
                    bucket: bucket.to_string(),
                });
            }
            pending.push((here, named));
        }
    }
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    out
}

/// The one skill `name` opens, on the machine `space` is, in the checkout `cwd`.
///
/// # Invariant
///
/// The precedence is `Bucket::ALL`: a session's import beats the checkout's own skill,
/// which beats this home's, which beats the machine's, and a name in two layers is the
/// first one read.
pub async fn find(
    space: &crate::space::Space,
    cwd: &Path,
    name: &str,
    imports: &[Found],
) -> Option<Found> {
    installed_in(space, cwd, imports)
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

/// The same row for a skill this machine holds, which is what `roots` reads.
pub(crate) fn row(skill: &Skill) -> Value {
    json!({
        "name": skill.name,
        "description": skill.description,
        "path": skill.path.display().to_string(),
        "bucket": skill.bucket.as_str(),
    })
}

/// The bucket a row's word names, for the door that runs what a walk found.
///
/// # Invariant
///
/// One reader for every door that turns a found row into a runnable skill, so the
/// session layer is spelled once; a word this build does not know is the machine's,
/// which is what a row written before a layer existed reads.
pub fn bucket_of(word: &str) -> ::skill::Bucket {
    match word {
        "session" => ::skill::Bucket::Session,
        "project" => ::skill::Bucket::Project,
        "harness" => ::skill::Bucket::Harness,
        _ => ::skill::Bucket::General,
    }
}
