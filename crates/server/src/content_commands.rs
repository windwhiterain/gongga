//! The commands the content declares, published by this server.
//!
//! See `docs/notes/server-content-commands.md`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex as TokioMutex;

use protocol::{ArgSpec, CommandSpec, CommandTarget};

use crate::tools::ToolRegistry;
use crate::tools::skill::Skills;
use crate::tools::spec::{Argument as Row, ToolSpec};

/// How long a package may take to answer what it publishes.
///
/// # Invariant
///
/// A hang guard, not a budget: a greeting is built while a client waits for it, and a
/// package that read stdin and never answered would hold that greeting forever.
const MANIFEST_DEADLINE: Duration = Duration::from_secs(10);

/// The derived manifest cache format, independent of the content protocol.
const CACHE_VERSION: u32 = 3;
/// The cache lives under the home, never in the content checkout.
const CACHE_FILE: &str = "content-commands.json";

/// What the content declares, and what the last read of it answered.
pub struct ContentCommands {
    /// The home whose content declares them.
    home: PathBuf,
    /// Manifest and fingerprint state; a guard is never held across an `.await`.
    state: Mutex<State>,
    /// Last routes `commands` published; `route` clones the `Arc` and drops the lock.
    routes: RwLock<Arc<HashMap<String, Route>>>,
    /// Serializes `commands` runs only; `route` never touches it.
    refresh: TokioMutex<()>,
    /// What each declared function takes, for the rows that forward to it.
    declared: crate::tools::Declared,
}

/// What one publish reads besides the content itself.
pub struct Publish<'a> {
    /// The interpreter and this home's contract, which a manifest request runs under.
    pub skills: Option<&'a Skills>,
    /// The rows: what an argument of a published name is called on an operator's line.
    pub tools: &'a ToolRegistry,
    /// The names this server already answers, which a declaration may not take.
    pub reserved: &'a [String],
}

/// One declaration with the arguments its function answered with.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Manifest {
    name: String,
    skill: String,
    function: String,
    /// The docstring's first paragraph, as the package answered it: what the
    /// function does, in the docstring's own words.
    #[serde(default)]
    description: Option<String>,
    arguments: Vec<Signature>,
}

/// One argument of one declared function, as the contract answered it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Signature {
    name: String,
    required: bool,
    /// SPEC's spelling of the annotation's type (`Session`, `path`, `list[Cmd]`).
    spec: Option<String>,
    /// The value placeholder an `Annotated` annotation names, when it names one.
    hint: Option<String>,
    /// The JSON Schema type the annotation named; `None` is no type stated.
    type_of: Option<String>,
    /// What an array's elements are, when the annotation named one.
    items: Option<String>,
    /// What the function's docstring `Args:` block says about it, when it says anything.
    #[serde(default)]
    description: Option<String>,
}

/// What a published name runs: the function, and the skill that holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub skill: String,
    pub function: String,
}

#[derive(Default)]
struct State {
    /// What was read last; `None` until something was.
    fingerprint: Option<Fingerprint>,
    manifests: Vec<Manifest>,
    /// One line per declaration that could not be read, kept for the diagnosis.
    problems: Vec<String>,
}

/// What moves when the content has moved: the commit, its declarations, and each
/// declared package's one file.
#[derive(Debug, PartialEq, Eq, Clone, Serialize, Deserialize)]
struct Fingerprint {
    commit: String,
    declarations: Vec<(String, String, String)>,
    packages: Vec<PackageFile>,
}

/// A package as it stood when it was last read: a local edit re-asks what it publishes.
#[derive(Debug, PartialEq, Eq, Clone, Serialize, Deserialize)]
struct PackageFile {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
}

/// A successful discovery, reusable only for the exact fingerprint that produced it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Cached {
    version: u32,
    fingerprint: Fingerprint,
    manifests: Vec<Manifest>,
}

impl ContentCommands {
    pub fn new(home: PathBuf, declared: crate::tools::Declared) -> Arc<Self> {
        Arc::new(Self {
            home,
            state: Mutex::new(State::default()),
            routes: RwLock::new(Arc::new(HashMap::new())),
            refresh: TokioMutex::new(()),
            declared,
        })
    }

    /// The commands to publish now, asking a package again only when it changed.
    ///
    /// # Invariant
    ///
    /// One answer per call: what a client is greeted with and what a call is routed by are
    /// built together, so a name in one is a name in the other.
    pub async fn commands(&self, at: &Publish<'_>) -> Vec<CommandSpec> {
        // Single-flight for refreshes only; route() never waits on this mutex.
        let _refresh = self.refresh.lock().await;
        let declared = match self.declarations() {
            Ok(declared) => declared,
            Err(why) => {
                let fingerprint = self.fingerprint(&[]);
                let manifests = {
                    let mut state = self.lock_state();
                    if state.fingerprint.as_ref() != Some(&fingerprint) {
                        tracing::warn!(problem = %why, "no declared command could be read");
                        state.fingerprint = Some(fingerprint);
                        state.manifests.clear();
                        state.problems = vec![why];
                    }
                    state.manifests.clone()
                };
                return self.install(&manifests, at);
            }
        };
        let fingerprint = self.fingerprint(&declared);
        let known = self.lock_state().fingerprint.clone();
        if known.as_ref() != Some(&fingerprint) {
            // Cache IO and Python discovery run with neither state nor routes locked.
            let (manifests, problems) = match self.cached(&fingerprint) {
                Some(manifests) => {
                    tracing::debug!(
                        cache = %self.cache_path().display(),
                        "declared command manifests loaded"
                    );
                    (manifests, Vec::new())
                }
                None => {
                    let found = self.discover(&declared, at.skills).await;
                    if found.1.is_empty() {
                        self.write_cache(&fingerprint, &found.0);
                    }
                    found
                }
            };
            for problem in &problems {
                tracing::warn!(problem = %problem, "a declared command was not read");
            }
            let mut state = self.lock_state();
            state.fingerprint = Some(fingerprint);
            state.manifests = manifests;
            state.problems = problems;
        }
        let manifests = self.lock_state().manifests.clone();
        self.install(&manifests, at)
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Installs one snapshot's routes and arguments, returning its catalog rows.
    ///
    /// # Invariant
    ///
    /// The caller holds `refresh`, so `publish` builds catalog and routes from one
    /// `manifests` slice and no older `commands` call can install after a newer one.
    fn install(&self, manifests: &[Manifest], at: &Publish<'_>) -> Vec<CommandSpec> {
        let (published, routes) = publish(manifests, at);
        *self.routes.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(routes);
        self.publish_arguments(manifests);
        published
    }

    /// The derived cache beside the home's database, never in the content checkout.
    fn cache_path(&self) -> PathBuf {
        self.home.join("cache").join(CACHE_FILE)
    }

    /// A cache hit is only an optimization; unreadable or stale bytes ask Python again.
    fn cached(&self, fingerprint: &Fingerprint) -> Option<Vec<Manifest>> {
        let text = std::fs::read_to_string(self.cache_path()).ok()?;
        let cached: Cached = serde_json::from_str(&text).ok()?;
        (cached.version == CACHE_VERSION && cached.fingerprint == *fingerprint)
            .then_some(cached.manifests)
    }

    /// Failed discoveries are not cached, so the next start retries them.
    fn write_cache(&self, fingerprint: &Fingerprint, manifests: &[Manifest]) {
        let cached = Cached {
            version: CACHE_VERSION,
            fingerprint: fingerprint.clone(),
            manifests: manifests.to_vec(),
        };
        let Ok(bytes) = serde_json::to_vec(&cached) else {
            return;
        };
        let path = self.cache_path();
        if let Some(parent) = path.parent()
            && std::fs::create_dir_all(parent).is_err()
        {
            return;
        }
        if let Err(error) = std::fs::write(&path, bytes) {
            tracing::debug!(cache = %path.display(), %error, "declared command cache was not written");
        }
    }

    /// Writes what each function takes into the table every forwarding row derives from.
    ///
    /// # Invariant
    ///
    /// The one read of the content, published twice: the catalog names the arguments and
    /// this table hands the same ones to the rows, so a model, a check and an operator
    /// cannot disagree about what a declared function takes.
    fn publish_arguments(&self, manifests: &[Manifest]) {
        let mut table = self.declared.write().unwrap_or_else(|e| e.into_inner());
        table.clear();
        for manifest in manifests {
            table.insert(
                manifest.name.clone(),
                crate::tools::DeclaredFunction {
                    summary: manifest.description.clone(),
                    arguments: manifest.arguments.iter().map(argument_of).collect(),
                },
            );
        }
    }

    /// The call a published name runs, or `None` when no declaration answers it.
    ///
    /// # Invariant
    ///
    /// What [`Self::commands`] last published: the route map is swapped only with the
    /// catalog built from the same manifests, and reading it never awaits discovery.
    pub async fn route(&self, name: &str) -> Option<Route> {
        let routes = self
            .routes
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        routes.get(name).cloned()
    }

    /// What the content declares, at the commit this process installs.
    fn declarations(&self) -> Result<Vec<crate::ship::Command>, String> {
        let content = crate::ship::content(&self.home).map_err(|e| format!("{e:#}"))?;
        Ok(content.commands().to_vec())
    }

    fn fingerprint(&self, declared: &[crate::ship::Command]) -> Fingerprint {
        let roots = crate::tools::skill::roots(None);
        Fingerprint {
            commit: crate::ship::resolved_commit().unwrap_or_default(),
            declarations: declared
                .iter()
                .map(|c| (c.name.clone(), c.skill.clone(), c.function.clone()))
                .collect(),
            packages: declared
                .iter()
                .filter_map(|c| roots.find(&c.skill))
                .map(|skill| PackageFile::of(skill.dir()))
                .collect(),
        }
    }

    /// Asks every declared package what its functions take; a failure is kept, not fatal.
    async fn discover(
        &self,
        declared: &[crate::ship::Command],
        skills: Option<&Skills>,
    ) -> (Vec<Manifest>, Vec<String>) {
        let mut manifests = Vec::new();
        let mut problems = Vec::new();
        if declared.is_empty() {
            return (manifests, problems);
        }
        let Some(skills) = skills else {
            problems.push(
                "this build was given no skill programs, so no declared command can be read"
                    .to_string(),
            );
            return (manifests, problems);
        };
        let roots = crate::tools::skill::roots(None);
        let mut replies: HashMap<PathBuf, Result<Value, String>> = HashMap::new();
        for declaration in declared {
            match self
                .manifest(skills, &roots, declaration, &mut replies)
                .await
            {
                Ok(manifest) => manifests.push(manifest),
                Err(why) => problems.push(format!(
                    "{} ({} of {}): {why}",
                    declaration.name, declaration.function, declaration.skill
                )),
            }
        }
        (manifests, problems)
    }

    /// Asks one package what it publishes, and reads this declaration's function out of it.
    async fn manifest(
        &self,
        skills: &Skills,
        roots: &skill::Roots,
        declaration: &crate::ship::Command,
        replies: &mut HashMap<PathBuf, Result<Value, String>>,
    ) -> Result<Manifest, String> {
        let Some(skill) = roots.find(&declaration.skill) else {
            let known: Vec<String> = roots.all().iter().map(|skill| skill.name.clone()).collect();
            return Err(format!(
                "no skill is {:?} here; `ls_skill` lists {}",
                declaration.skill,
                if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                }
            ));
        };
        if !::skill::is_package(skill.dir()) {
            return Err(format!(
                "{} is not a Python package: it has no __init__.py, so it publishes no functions",
                skill.dir().display()
            ));
        }
        let directory = skill.dir().to_path_buf();
        if !replies.contains_key(&directory) {
            let reply = ask(skills, &self.home, skill.dir()).await;
            replies.insert(directory.clone(), reply);
        }
        let reply = match replies.get(&directory) {
            Some(reply) => reply.as_ref().map_err(|why| why.clone())?,
            None => return Err("the package manifest was not recorded".to_string()),
        };
        Ok(Manifest {
            name: declaration.name.clone(),
            skill: declaration.skill.clone(),
            function: declaration.function.clone(),
            description: description_of(&reply, &declaration.function),
            arguments: signature_of(&reply, &declaration.function)?,
        })
    }
}

/// What one package answered its manifest request with.
async fn ask(
    skills: &Skills,
    home: &std::path::Path,
    directory: &std::path::Path,
) -> Result<Value, String> {
    let package = ::skill::package_of(
        skills.python.as_deref(),
        &skills.args_for(directory),
        skills.lib.as_deref(),
    )?;
    let request = format!(
        "{}\n",
        serde_json::json!({
            "skill": directory.display().to_string(),
            "manifest": true,
        })
    );
    let mut env: Vec<(String, String)> = Vec::new();
    if let Some(lib) = skills.lib.as_deref() {
        env.push((
            "GONGGA_SKILL_LIB".to_string(),
            lib.to_string_lossy().into_owned(),
        ));
    }
    let mut leading = package.args.clone();
    leading.push(package.contract.display().to_string());
    let outcome = crate::tools::words::run(
        &package.python,
        &leading,
        Some(&request),
        home,
        &env,
        MANIFEST_DEADLINE,
    )
    .await?;
    if outcome.code != 0 {
        return Err(format!(
            "{} answered exit {}: {}",
            directory.display(),
            outcome.code,
            crate::script::head(&outcome.stderr)
        ));
    }
    reply_of(&outcome.stdout)
}
/// What one declared function takes, as a row a tool row may derive from.
///
/// # Invariant
///
/// The signature's own answer: a name, whether a call must carry it, the JSON Schema type
/// the annotation named, and the sentence the docstring's `Args:` block gives it. A type
/// it did not name stays empty, which is the one thing a row is still allowed to state.
/// See `tools::Declared`.
fn argument_of(signature: &Signature) -> Row {
    Row {
        name: signature.name.clone(),
        kind: signature
            .spec
            .clone()
            .or_else(|| signature.type_of.clone())
            .unwrap_or_default(),
        items: signature.items.clone(),
        required: signature.required,
        positional: None,
        hint: signature.hint.clone(),
        completion: Default::default(),
        examples: Vec::new(),
        sentence: signature.description.clone(),
    }
}

impl PackageFile {
    fn of(dir: &Path) -> Self {
        let path = dir.join("__init__.py");
        let meta = std::fs::metadata(&path).ok();
        Self {
            len: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: meta.and_then(|m| m.modified().ok()),
            path,
        }
    }
}

/// What the declarations that answered become, and the call each published name runs.
fn publish(manifests: &[Manifest], at: &Publish<'_>) -> (Vec<CommandSpec>, HashMap<String, Route>) {
    let reserved: HashSet<&str> = at.reserved.iter().map(String::as_str).collect();
    let mut routes = HashMap::new();
    let mut published = Vec::new();
    for manifest in manifests {
        if reserved.contains(manifest.name.as_str()) {
            continue;
        }
        let held = at.tools.get(&manifest.name);
        let row = held.as_ref().map(|tool| tool.spec());
        published.push(spec_of(manifest, row.as_ref()));
        routes.insert(
            manifest.name.clone(),
            Route {
                skill: manifest.skill.clone(),
                function: manifest.function.clone(),
            },
        );
    }
    (published, routes)
}

/// The row's argument of that name, when the row declares one.
fn argued<'a>(row: &'a ToolSpec, name: &str) -> Option<&'a Row> {
    row.parameters.iter().find(|argument| argument.name == name)
}

/// One declaration as the catalog entry an operator reads.
///
/// # Invariant
///
/// The words and the argument names are the function's own -- the docstring says what it
/// does and what its arguments are for, the signature says what it takes, and this file
/// adds no opinion: a row of the same name contributes only what prose cannot say, a
/// value's shape and its place on a line.
fn spec_of(manifest: &Manifest, row: Option<&ToolSpec>) -> CommandSpec {
    let description = manifest.description.clone().unwrap_or_else(|| {
        format!(
            "Run `{}` of the `{}` skill.",
            manifest.function, manifest.skill
        )
    });
    let args = manifest
        .arguments
        .iter()
        .map(|argument| {
            let said = row.and_then(|row| argued(row, &argument.name));
            let type_of = argument
                .spec
                .clone()
                .or_else(|| argument.type_of.clone())
                .or_else(|| said.map(|said| said.kind.clone()))
                .unwrap_or_else(|| "str".to_string());
            let (completions, hint) = protocol::argtype::completed(&type_of);
            ArgSpec {
                kind: protocol::argtype::sticky(&type_of).map(str::to_string),
                accepts: protocol::argtype::literal_values(&type_of).map(protocol::Accepts::Same),
                value_hint: said
                    .and_then(|said| said.hint())
                    .or_else(|| argument.hint.clone())
                    .or(hint),
                completions: said.map(|said| said.completion()).unwrap_or(completions),
                type_of,
                name: argument.name.clone(),
                description: argument.description.clone().unwrap_or_default(),
                required: argument.required,
                sticky_to: None,
                schema: None,
                update: false,
            }
        })
        .collect();
    CommandSpec {
        target: CommandTarget::Server,
        skill: Some(manifest.skill.clone()),
        name: manifest.name.clone(),
        description,
        args,
    }
}

/// What one function takes, read out of the manifest a package answered with.
fn signature_of(reply: &Value, function: &str) -> Result<Vec<Signature>, String> {
    let functions = reply
        .get("functions")
        .and_then(Value::as_object)
        .ok_or("the manifest has no `functions` object")?;
    let Some(rows) = functions.get(function) else {
        let known: Vec<&String> = functions.keys().collect();
        return Err(format!(
            "the package publishes no {:?}; it publishes {}",
            function,
            if known.is_empty() {
                "nothing".to_string()
            } else {
                known
                    .iter()
                    .map(|name| name.as_str())
                    .collect::<Vec<&str>>()
                    .join(", ")
            }
        ));
    };
    let rows = rows
        .as_array()
        .ok_or("a function's arguments are a list of {name, required}")?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let name = row.get("name").and_then(Value::as_str)?;
            Some(Signature {
                name: name.to_string(),
                required: row
                    .get("required")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                spec: row.get("spec").and_then(Value::as_str).map(str::to_string),
                hint: row.get("hint").and_then(Value::as_str).map(str::to_string),
                type_of: row.get("type").and_then(Value::as_str).map(str::to_string),
                items: row.get("items").and_then(Value::as_str).map(str::to_string),
                description: row
                    .get("description")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                    .map(str::to_string),
            })
        })
        .collect())
}

/// The docstring's first paragraph for one function, as the package answered it.
///
/// # Invariant
///
/// The sentence belongs to the docstring and nowhere else: the package writes it into the
/// manifest reply's `descriptions` map, so a function the package gives no paragraph
/// leaves it absent rather than named twice.
fn description_of(reply: &Value, function: &str) -> Option<String> {
    reply
        .get("descriptions")
        .and_then(Value::as_object)
        .and_then(|descriptions| descriptions.get(function))
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// The one JSON object a manifest request answered: its last non-empty stdout line.
fn reply_of(stdout: &str) -> Result<Value, String> {
    let Some(line) = stdout.lines().rev().find(|line| !line.trim().is_empty()) else {
        return Err("the manifest request answered nothing on stdout".to_string());
    };
    serde_json::from_str(line).map_err(|e| {
        format!(
            "the manifest is not one JSON object: {e}; it answered {}",
            line.chars().take(200).collect::<String>()
        )
    })
}
