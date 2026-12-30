//! One session's skill set and the uv environment built with it, on every device.
//!
//! See `docs/notes/server-skill-env.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::session::SessionManager;
use crate::space::Space;
use crate::tools::skill::Found;
use crate::tools::{ToolContext, words};

/// The directory names a skill copy never carries: caches and checkouts, not its code.
const SKIPPED: [&str; 4] = [".venv", "__pycache__", ".git", "node_modules"];

/// The file a set root records what it holds with: written last, read by the next build.
const MANIFEST: &str = ".gongga-skill-set.json";

/// The two directories the runtime occupies in a set root; no skill may take their names.
const RUNTIME: [&str; 2] = ["gongga", "ptc"];
/// The session-owned scratch skill inside a set root; no copied skill may take its name.
///
/// # Invariant
///
/// Seeded by the first PTC prepare and never written or removed by a sync afterwards:
/// its bytes are the session's own. The environment script installs it like any package
/// skill, so a changed `pyproject.toml` is a new generation, and scripts the session
/// writes there are importable through the set root without a rebuild.
const SCRATCH: &str = "scratch";
/// The scratch package's seed: a docstring only, so the kernel's startup import is trivial.
const SCRATCH_INIT: &str = "\"\"\"Session-owned scratch space: temporary scripts and dependencies for the PTC kernel.\"\"\"\n";
/// The scratch project's seed: hatchling builds it, so `uv pip install -e`
/// puts the directory on the import path.
const SCRATCH_PROJECT: &str = r#"[project]
name = "gongga-scratch"
version = "0.1.0"
description = "Session-owned scratch scripts and dependencies for the PTC kernel"
requires-python = ">=3.9"
dependencies = []

[build-system]
requires = ["hatchling"]
build-backend = "hatchling.build"

[tool.hatch.build.targets.wheel]
only-include = ["__init__.py"]
"#;

/// One environment build at a time: the content script writes one selection per root.
static PREPARE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What one built environment is known by: its device, its session and its markers.
type CacheKey = (String, String, String);

/// The environments this process already built, verified by a look before they are reused.
static CACHE: LazyLock<Mutex<BTreeMap<CacheKey, Prepared>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// One machine a session's skill set is built on.
#[derive(Debug, Clone)]
pub struct Device {
    pub space: Space,
    /// The name this process knows the machine by, for the cache key.
    pub tag: String,
    /// The root the device's environment files live under: the home here,
    /// `<peer home>/.gongga` on a peer.
    pub root: String,
}

/// The materialised skill set, and the uv environment the content script selected for it.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub device: Device,
    pub set_root: String,
    /// The runtime's `gongga` directory inside the set root: the contract and client.
    pub gongga: String,
    /// The environment the content script selected, spelled by its machine.
    pub environment: String,
    /// The interpreter inside that environment, spelled by its machine.
    pub python: String,
}

impl Prepared {
    fn gongga_skill(&self) -> String {
        join_path(&self.gongga, "gongga_skill.py")
    }

    /// The `gongga-cli` name the device root's `bin` holds for every peer skill.
    pub fn gongga_cli(&self) -> String {
        join_path(&join_path(&self.device.root, "bin"), "gongga-cli")
    }
}

/// The program a PTC channel starts as, its leading words, and its environment.
pub struct Kernel {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// What a set root holds, as the last completed sync wrote it.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Manifest {
    #[serde(default)]
    runtime: String,
    #[serde(default)]
    skills: BTreeMap<String, Record>,
}

/// One copied skill: what it is, what its bytes hashed to, and where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    name: String,
    hash: String,
    origin: String,
    markers: String,
}

/// The runtime files every set root carries, under `gongga/` and `ptc/`.
struct Runtime {
    files: Vec<(String, Vec<u8>)>,
    hash: String,
}

/// One skill the session can open, as the set root will hold it.
struct Source {
    name: String,
    origin: String,
    space: Space,
    /// The origin directory in its machine's spelling.
    plain: String,
    /// The directory name under the set root.
    target: String,
    /// The digest of the files that can change its dependencies.
    markers: String,
}

/// FNV-1a over byte runs, with a separator between runs: the one digest made here.
fn digest(parts: &[&[u8]]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in *part {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The first eight hex digits of a digest: the disambiguator a name carries.
fn short(parts: &[&[u8]]) -> String {
    digest(parts)[..8].to_string()
}

/// One content key over files, each as its relative spelling and then its bytes.
fn files_hash(files: &[(String, Vec<u8>)]) -> String {
    let mut parts: Vec<&[u8]> = Vec::with_capacity(files.len() * 2);
    for (path, bytes) in files {
        parts.push(path.as_bytes());
        parts.push(bytes.as_slice());
    }
    digest(&parts)
}

fn join_path(directory: &str, name: &str) -> String {
    format!("{}/{}", directory.trim_end_matches(['/', '\\']), name)
}

/// Whether two paths name the same directory, by this machine's own spelling rules.
///
/// # Invariant
///
/// One comparison for the runtime's two directories: a canonicalised path and a joined
/// one may differ in separator, case and a `\\?\` prefix on Windows, and are one place.
fn same_path(left: &str, right: &str) -> bool {
    let normal = |path: &str| -> String {
        let path = path.strip_prefix(r"\\?\").unwrap_or(path);
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/').to_string();
        match cfg!(windows) {
            true => path.to_lowercase(),
            false => path,
        }
    };
    normal(left) == normal(right)
}

/// Whether one manifest key is a plain directory name, never a path that climbs.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':'])
}

/// The session key a set root is named by: one directory per session name.
fn key_of(session: &str) -> String {
    digest(&[session.as_bytes()])
}

/// The skills a session can open, in the walk's order, each name taken once.
///
/// # Invariant
///
/// The first row of a name is the one a call opens, so a set root built from this list
/// holds exactly the walk's precedence: imports, then the checkout, then this home,
/// then the machine.
pub async fn session_skills(
    sessions: &SessionManager,
    session: &str,
    space: &Space,
    cwd: &Path,
) -> Vec<Found> {
    let imports = crate::tools::skill::imported(sessions, session, space).await;
    let mut all = crate::tools::skill::installed_in(space, space, cwd, &imports).await;
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    all.retain(|skill| seen.insert(skill.name.clone()));
    all
}

/// The device `machine` names: this machine when it is `None`, a peer otherwise.
async fn device_of(
    sessions: &SessionManager,
    home: &Path,
    machine: Option<&str>,
) -> Result<Device, String> {
    match machine {
        None => Ok(Device {
            space: Space::local(),
            tag: "local".to_string(),
            root: home.to_string_lossy().into_owned(),
        }),
        Some(name) => {
            let space = sessions
                .space_for(Some(name))
                .map_err(|e| format!("could not reach {name:?} for its skill environment: {e}"))?;
            let peer_home = space.home().await.map_err(|e| {
                format!("could not locate {name:?}'s home for its skill environment: {e}")
            })?;
            Ok(Device {
                space,
                tag: format!("remote:{name}"),
                root: format!("{}/.gongga", peer_home.trim_end_matches('/')),
            })
        }
    }
}

/// The runtime's files, read here and copied to every set root under `gongga/` and `ptc/`.
///
/// # Invariant
///
/// One copy of the runtime per set root: a skill named `gongga` or `ptc` elsewhere is
/// not the runtime and takes a disambiguated name, so the two directories hold exactly
/// the content's own files and `ptc`'s `../gongga` path source resolves inside the set.
fn runtime_sources(home: &Path) -> Result<Runtime, String> {
    let mut files = Vec::new();
    for (name, directory) in RUNTIME.iter().map(|name| {
        (
            *name,
            if *name == "gongga" {
                crate::ship::python(home)
            } else {
                crate::ship::ptc(home)
            },
        )
    }) {
        let entries = std::fs::read_dir(&directory).map_err(|e| {
            format!(
                "could not read the skill runtime {}: {e}",
                directory.display()
            )
        })?;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let file = entry.file_name().to_string_lossy().into_owned();
            if !(file.ends_with(".py") || file == "pyproject.toml" || file == "uv.lock") {
                continue;
            }
            let bytes = std::fs::read(&path)
                .map_err(|e| format!("could not read {}: {e}", path.display()))?;
            files.push((format!("{name}/{file}"), bytes));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    if files.is_empty() {
        return Err(format!(
            "{} carries no skill runtime files",
            crate::ship::python(home).display()
        ));
    }
    Ok(Runtime {
        hash: files_hash(&files),
        files,
    })
}

/// The directory name one copied skill takes under the set root.
///
/// # Invariant
///
/// A plain name of this server's sanitising: no separator, never `.`/`..`, and never
/// the runtime's own `gongga`/`ptc` nor the session's `scratch` -- a skill of such a
/// name would shadow what the set root itself holds.
fn target_name(found: &Found, plain: &str) -> String {
    let base = plain.trim_end_matches(['/', '\\']);
    let base = base.rsplit(['/', '\\']).next().unwrap_or(base);
    let mut name: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() || name == "." || name == ".." {
        name = format!("skill-{}", short(&[found.dir.as_bytes()]));
    }
    if RUNTIME
        .iter()
        .chain(std::iter::once(&SCRATCH))
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
    {
        name = format!("{name}-{}", short(&[found.dir.as_bytes()]));
    }
    name
}

/// The digest of what can change a skill's dependencies without changing its code.
async fn markers_of(space: &Space, plain: &str) -> String {
    let mut markers: Vec<(String, Vec<u8>)> = Vec::new();
    for name in ["pyproject.toml", "uv.lock"] {
        if let Some(bytes) = space.read_bytes(&join_path(plain, name)).await {
            markers.push((name.to_string(), bytes));
        }
    }
    files_hash(&markers)
}

/// The skills that are copied into a set root, one `Source` per package skill.
async fn sources(
    sessions: &SessionManager,
    home: &Path,
    skills: &[Found],
) -> Result<Vec<Source>, String> {
    let gongga = crate::ship::python(home);
    let ptc = crate::ship::ptc(home);
    let gongga = gongga.to_string_lossy().into_owned();
    let ptc = ptc.to_string_lossy().into_owned();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for found in skills {
        let (machine, plain) = match crate::space::machine_of(&found.dir) {
            Some((name, plain)) => (name, plain),
            None => (None, found.dir.as_str()),
        };
        let space = match machine {
            None => Space::local(),
            Some(name) => sessions.space_for(Some(name)).map_err(|e| {
                format!(
                    "skill {:?} names a machine this server cannot reach: {e}",
                    found.name
                )
            })?,
        };
        if space.is_local() && (same_path(plain, &gongga) || same_path(plain, &ptc)) {
            continue;
        }
        let plain = plain.trim_end_matches(['/', '\\']);
        let package = match space.is_local() {
            true => ::skill::is_package(Path::new(plain)),
            false => match space.stat(&join_path(plain, "__init__.py")).await {
                Some(file) => file.exists && file.is_file,
                None => {
                    return Err(format!(
                        "could not ask {} about {plain}: the peer did not answer",
                        space.describe()
                    ));
                }
            },
        };
        if !package {
            continue;
        }
        let markers = markers_of(&space, plain).await;
        let base = target_name(found, plain);
        let mut target = base.clone();
        let mut salt = 0u32;
        while taken.contains(&target.to_lowercase()) {
            salt += 1;
            target = match salt {
                1 => format!("{base}-{}", short(&[found.dir.as_bytes()])),
                other => format!(
                    "{base}-{}",
                    short(&[found.dir.as_bytes(), &other.to_le_bytes()])
                ),
            };
        }
        taken.insert(target.to_lowercase());
        out.push(Source {
            name: found.name.clone(),
            origin: found.dir.clone(),
            space,
            plain: plain.to_string(),
            target,
            markers,
        });
    }
    Ok(out)
}

/// What makes a built environment stale without any tree being read.
fn set_markers(runtime: &str, sources: &[Source]) -> String {
    let mut rows: Vec<(String, String)> = sources
        .iter()
        .map(|source| (source.target.clone(), source.markers.clone()))
        .collect();
    rows.sort();
    let mut text = runtime.to_string();
    for (target, markers) in rows {
        text.push('\n');
        text.push_str(&target);
        text.push(' ');
        text.push_str(&markers);
    }
    digest(&[text.as_bytes()])
}

/// Whether one file exists on the device, as that machine answers.
async fn exists(space: &Space, path: &str) -> bool {
    match space.is_local() {
        true => Path::new(path).is_file(),
        false => space
            .stat(path)
            .await
            .is_some_and(|file| file.exists && file.is_file),
    }
}

/// Writes the `gongga-cli` pair into a peer device root's `bin`.
///
/// # Invariant
///
/// Every peer skill and kernel gets the same command as this home's shell: the
/// builder's two texts, rooted in the set's runtime directory through
/// `GONGGA_SKILL_LIB`. One device root holds the pair for all its sets.
async fn install_command(device: &Device, timeout: Duration) -> Result<(), String> {
    if device.space.is_local() {
        return Ok(());
    }
    let directory = join_path(&device.root, "bin");
    let (sh, cmd) = crate::shell_command::peer_cli();
    for (name, body) in [("gongga-cli", sh), ("gongga-cli.cmd", cmd)] {
        let path = join_path(&directory, name);
        device
            .space
            .write_bytes(&path, body.as_bytes(), Some(timeout))
            .await
            .map_err(|e| format!("could not place {path} on {}: {e}", device.space.describe()))?;
    }
    let path = join_path(&directory, "gongga-cli");
    let args = vec![
        "-c".to_string(),
        "chmod +x \"$1\"".to_string(),
        "gongga-cli".to_string(),
        path.clone(),
    ];
    match device
        .space
        .run_remote(Path::new(""), "bash", &args, None, &[], Some(timeout))
        .await
    {
        Ok(run) if run.succeeded() => Ok(()),
        Ok(run) => Err(format!(
            "could not make {path} executable on {}: {}",
            device.space.describe(),
            String::from_utf8_lossy(&run.stderr).trim()
        )),
        Err(why) => Err(format!(
            "could not make {path} executable on {}: {why}",
            device.space.describe()
        )),
    }
}

/// Removes one directory on the device; a directory that is already gone is no failure.
async fn remove_dir(space: &Space, path: &str, timeout: Duration) -> Result<(), String> {
    if space.is_local() {
        return match std::fs::remove_dir_all(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("could not remove {path}: {e}")),
        };
    }
    let args = vec![
        "-c".to_string(),
        "rm -rf -- \"$1\"".to_string(),
        "gongga-skill-set".to_string(),
        path.to_string(),
    ];
    match space
        .run_remote(Path::new(""), "bash", &args, None, &[], Some(timeout))
        .await
    {
        Ok(run) if run.succeeded() => Ok(()),
        Ok(run) => Err(format!(
            "could not remove {path} on {}: {}",
            space.describe(),
            String::from_utf8_lossy(&run.stderr).trim()
        )),
        Err(why) => Err(format!(
            "could not remove {path} on {}: {why}",
            space.describe()
        )),
    }
}

/// Every file of one skill directory, with its relative spelling, caches left out.
///
/// # Invariant
///
/// The tree is read through the space that owns it, so a peer skill is copied from the
/// peer and never through a local path. A directory already visited is not read again,
/// so a link that loops back is one visit; the set is keyed by the directory really
/// read, not by the spelling asked for.
async fn tree(space: &Space, dir: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut files = Vec::new();
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut pending: Vec<(String, String)> = vec![(dir.to_string(), String::new())];
    while let Some((at, relative)) = pending.pop() {
        let Some((read, entries)) = space.list(&at).await else {
            return Err(format!(
                "could not list {at} on {} to copy it into the skill set",
                space.describe()
            ));
        };
        if !visited.insert(read.clone()) {
            continue;
        }
        for entry in entries {
            let rel = match relative.is_empty() {
                true => entry.name.clone(),
                false => format!("{relative}/{}", entry.name),
            };
            let path = join_path(&read, &entry.name);
            if entry.is_dir {
                if SKIPPED
                    .iter()
                    .any(|skip| entry.name.eq_ignore_ascii_case(skip))
                {
                    continue;
                }
                pending.push((path, rel));
            } else if entry.is_file {
                let Some(bytes) = space.read_bytes(&path).await else {
                    return Err(format!(
                        "could not read {path} on {} to copy it into the skill set",
                        space.describe()
                    ));
                };
                files.push((rel, bytes));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// Brings one set root up to date with `runtime` and `sources`.
///
/// # Invariant
///
/// The manifest is written last: an interrupted sync is retried, not believed. A
/// changed tree is rewritten whole, an unchanged one left alone, a skill that left
/// the set goes; a key that is not a plain name is never removed. `scratch` is not
/// a manifest skill: a sync neither writes nor removes it, and `target_name`
/// reserves its name.
async fn sync(
    device: &Device,
    set_root: &str,
    runtime: &Runtime,
    sources: &[Source],
    timeout: Duration,
) -> Result<(), String> {
    let space = &device.space;
    let manifest_at = join_path(set_root, MANIFEST);
    let mut manifest: Manifest = match space.read_bytes(&manifest_at).await {
        Some(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        None => Manifest::default(),
    };
    let mut dirty = false;
    if manifest.runtime != runtime.hash {
        for name in RUNTIME {
            remove_dir(space, &join_path(set_root, name), timeout).await?;
        }
        for (path, bytes) in &runtime.files {
            let at = join_path(set_root, path);
            space
                .write_bytes(&at, bytes, Some(timeout))
                .await
                .map_err(|e| format!("could not place {at} on {}: {e}", space.describe()))?;
        }
        manifest.runtime = runtime.hash.clone();
        dirty = true;
    }
    let mut kept: BTreeMap<String, Record> = BTreeMap::new();
    for source in sources {
        let files = tree(&source.space, &source.plain).await?;
        let record = Record {
            name: source.name.clone(),
            hash: files_hash(&files),
            origin: source.origin.clone(),
            markers: source.markers.clone(),
        };
        let previous = manifest.skills.get(&source.target);
        let same =
            previous.is_some_and(|old| old.hash == record.hash && old.markers == record.markers);
        if !same {
            let target = join_path(set_root, &source.target);
            remove_dir(space, &target, timeout).await?;
            for (relative, bytes) in &files {
                let at = join_path(&target, relative);
                space
                    .write_bytes(&at, bytes, Some(timeout))
                    .await
                    .map_err(|e| format!("could not place {at} on {}: {e}", space.describe()))?;
            }
        }
        if previous != Some(&record) {
            dirty = true;
        }
        kept.insert(source.target.clone(), record);
    }
    let gone: Vec<String> = manifest
        .skills
        .keys()
        .filter(|target| !kept.contains_key(*target))
        .cloned()
        .collect();
    for target in gone {
        if is_plain_name(&target) {
            let at = join_path(set_root, &target);
            remove_dir(space, &at, timeout).await?;
        }
        dirty = true;
    }
    manifest.skills = kept;
    if dirty {
        let bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| format!("could not describe the skill set: {e}"))?;
        space
            .write_bytes(&manifest_at, &bytes, Some(timeout))
            .await
            .map_err(|e| {
                format!(
                    "could not record the skill set at {manifest_at} on {}: {e}",
                    space.describe()
                )
            })?;
    }
    Ok(())
}

/// Runs the content script that selects the generation for one set root.
async fn build(device: &Device, set_root: &str, timeout: Duration) -> Result<String, String> {
    let uv = match device.space.is_local() {
        true => crate::config::detect_uv()
            .ok_or_else(|| "no uv on this machine to build the skill environment".to_string())?
            .to_string_lossy()
            .into_owned(),
        false => device.space.uv().await.map_err(|e| {
            format!(
                "could not find uv on {} to build the skill environment: {e}",
                device.space.describe()
            )
        })?,
    };
    let ptc = join_path(set_root, "ptc");
    let args = vec![
        "run".to_string(),
        "--no-project".to_string(),
        "python".to_string(),
        join_path(&ptc, "gongga_ptc_env.py"),
        "--project".to_string(),
        ptc,
        "--skills".to_string(),
        set_root.to_string(),
    ];
    // The script reads its home, machine root and uv from these three, nothing else.
    let env = vec![
        ("GONGGA_HOME".to_string(), device.root.clone()),
        ("GONGGA_AGENTS_HOME".to_string(), device.root.clone()),
        ("GONGGA_UV".to_string(), uv.clone()),
    ];
    let (code, stdout, stderr) = match device.space.is_local() {
        true => {
            let outcome = words::run(
                Path::new(&uv),
                &args,
                None,
                Path::new(set_root),
                &env,
                timeout,
            )
            .await
            .map_err(|why| format!("could not build the skill environment: {why}"))?;
            (outcome.code, outcome.stdout, outcome.stderr)
        }
        false => {
            let run = device
                .space
                .run_remote(Path::new(""), &uv, &args, None, &env, Some(timeout))
                .await
                .map_err(|why| {
                    format!(
                        "could not build the skill environment on {}: {why}",
                        device.space.describe()
                    )
                })?;
            (
                run.exit.unwrap_or(-1),
                String::from_utf8_lossy(&run.stdout).into_owned(),
                String::from_utf8_lossy(&run.stderr).into_owned(),
            )
        }
    };
    let selected = stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .next_back()
        .unwrap_or("");
    if code != 0 || selected.is_empty() {
        let detail = stderr.trim();
        return Err(format!(
            "the skill environment script exited {code}{}",
            match detail.is_empty() {
                true => String::new(),
                false => format!(": {detail}"),
            }
        ));
    }
    Ok(selected.to_string())
}

/// The interpreter inside one built environment, looked up where uv puts it.
async fn interpreter(device: &Device, environment: &str) -> Result<String, String> {
    for relative in ["Scripts/python.exe", "bin/python"] {
        let at = join_path(environment, relative);
        if exists(&device.space, &at).await {
            return Ok(at);
        }
    }
    Err(format!(
        "the skill environment {environment} on {} has no interpreter",
        device.space.describe()
    ))
}

/// Builds or reuses the session's skill set on `machine`; also answers whether
/// this call seeded the scratch skill.
///
/// # Invariant
///
/// One `prepare` at a time: the content script writes the device root's one
/// selection file, and concurrent builds would race over it. A `full = false` call
/// answers from the cache only when the interpreter and its contract are both still
/// there; anything else syncs and builds. Only the PTC door seeds scratch, under
/// this same lock, so two first calls notify once.
pub async fn prepare(
    sessions: &SessionManager,
    home: &Path,
    session: &str,
    skills: &[Found],
    machine: Option<&str>,
    scratch: bool,
    full: bool,
    timeout: Duration,
) -> Result<(Prepared, bool), String> {
    let _one = PREPARE.lock().await;
    let device = device_of(sessions, home, machine).await?;
    let runtime = runtime_sources(home)?;
    let sources = sources(sessions, home, skills).await?;
    let key = key_of(session);
    let set_root = format!("{}/skill-set/{key}", device.root.trim_end_matches('/'));
    let markers = set_markers(&runtime.hash, &sources);
    let cache_key: CacheKey = (device.tag.clone(), key, markers);
    if !full {
        let hit = CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cache_key)
            .cloned();
        if let Some(prepared) = hit
            && exists(&device.space, &prepared.python).await
            && exists(&device.space, &prepared.gongga_skill()).await
        {
            return Ok((prepared, false));
        }
    }
    sync(&device, &set_root, &runtime, &sources, timeout).await?;
    let seeded = if scratch {
        seed_scratch(&device, &set_root, timeout).await?
    } else {
        false
    };
    install_command(&device, timeout).await?;
    let environment = build(&device, &set_root, timeout).await?;
    let python = interpreter(&device, &environment).await?;
    let prepared = Prepared {
        device,
        set_root: set_root.clone(),
        gongga: join_path(&set_root, "gongga"),
        environment,
        python,
    };
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(cache_key, prepared.clone());
    Ok((prepared, seeded))
}

/// Seeds the session's scratch skill into its set root, once.
///
/// # Invariant
///
/// The marker is `pyproject.toml`: present means the session owns the directory and
/// nothing here writes it again; absent means a seed interrupted or never started,
/// so both files are written whole. The environment script installs it like any
/// package skill: scripts are live through the set root, a changed dependency list
/// is a new generation.
async fn seed_scratch(device: &Device, set_root: &str, timeout: Duration) -> Result<bool, String> {
    let space = &device.space;
    let directory = join_path(set_root, SCRATCH);
    if exists(space, &join_path(&directory, "pyproject.toml")).await {
        return Ok(false);
    }
    for (name, contents) in [
        ("__init__.py", SCRATCH_INIT),
        ("pyproject.toml", SCRATCH_PROJECT),
    ] {
        let at = join_path(&directory, name);
        space
            .write_bytes(&at, contents.as_bytes(), Some(timeout))
            .await
            .map_err(|e| format!("could not seed {at} on {}: {e}", space.describe()))?;
    }
    Ok(true)
}

/// Removes one session's skill set everywhere known here; answers what could
/// not be removed -- reported, not fatal.
///
/// # Invariant
///
/// The set root is the session's own, scratch included: a delete takes it whole;
/// generations are shared by fingerprint and stay. The local root is named by the
/// session key; a peer's is known only while cached, so a restart leaves peer roots
/// behind. An entry is evicted even when removal failed: the next build must not
/// believe a half-removed tree.
pub async fn discard(home: &Path, session: &str, timeout: Duration) -> Vec<String> {
    let key = key_of(session);
    let mut targets: Vec<(Space, String)> = Vec::new();
    {
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let mut gone: Vec<CacheKey> = Vec::new();
        for (cache_key, prepared) in cache.iter() {
            if cache_key.1 != key {
                continue;
            }
            targets.push((prepared.device.space.clone(), prepared.set_root.clone()));
            gone.push(cache_key.clone());
        }
        for cache_key in gone {
            cache.remove(&cache_key);
        }
    }
    let local = format!(
        "{}/skill-set/{key}",
        home.to_string_lossy().trim_end_matches('/')
    );
    if !targets.iter().any(|(_, root)| *root == local) {
        targets.push((Space::local(), local));
    }
    let mut problems = Vec::new();
    for (space, root) in targets {
        if let Err(why) = remove_dir(&space, &root, timeout).await {
            problems.push(why);
        }
    }
    problems
}

/// The PTC kernel a channel starts as, on the machine `machine` names.
///
/// # Invariant
///
/// The kernel is the built environment's own interpreter, not a uv run: the set root
/// already holds the PTC project and every reachable skill, and a kernel on a peer must
/// not inherit this machine's home, key or HTTP endpoint.
pub async fn ptc_kernel(ctx: &ToolContext, machine: Option<&str>) -> Result<Kernel, String> {
    let skills = session_skills(&ctx.sessions, &ctx.session, &ctx.space, &ctx.cwd).await;
    let (prepared, seeded) = prepare(
        &ctx.sessions,
        &ctx.home,
        &ctx.session,
        &skills,
        machine,
        true,
        true,
        ctx.python_timeout,
    )
    .await?;
    if seeded {
        // Told through the inbox, not the Result: SPEC's shape stays, and the notice
        // survives a first call whose wait ran out.
        let directory = join_path(&prepared.set_root, SCRATCH);
        let spelled = match machine {
            None => directory,
            Some(name) => format!("remote://{name}/{directory}"),
        };
        let message = format!(
            "ptc: this session's scratch skill is at {spelled}. Write temporary scripts \
             there (importable as scratch.<name> in the running kernel) and state temporary \
             Python dependencies in its pyproject.toml; a changed dependency list takes \
             effect on the next kernel: del_channel the ptc channel and run a new cell \
             (the namespace resets). The directory is removed with the session."
        );
        if let Err(why) =
            crate::commands::deliver_injected(&ctx.session, message, false, None).await
        {
            tracing::warn!(
                session = %ctx.session,
                error = %why,
                "could not tell the session where its scratch skill is"
            );
        }
    }
    let mut env = match machine {
        None => {
            let mut env = ctx.env.clone();
            env.retain(|(name, _)| name != "GONGGA_PTC_SKILLS" && name != "UV_PROJECT_ENVIRONMENT");
            env.push(("GONGGA_PTC_SKILLS".to_string(), prepared.set_root.clone()));
            env
        }
        Some(_) => {
            let door = prepared
                .device
                .space
                .http_door()
                .await
                .map_err(|e| e.to_string())?;
            let mut env = vec![
                ("GONGGA_PTC_SKILLS".to_string(), prepared.set_root.clone()),
                (
                    "GONGGA_AGENTS_HOME".to_string(),
                    prepared.device.root.clone(),
                ),
            ];
            if let Some((_, session)) = ctx.env.iter().find(|(name, _)| name == "GONGGA_SESSION") {
                env.push(("GONGGA_SESSION".to_string(), session.clone()));
            }
            env.push(("GONGGA_HTTP".to_string(), door.endpoint));
            env.push(("GONGGA_KEY".to_string(), door.key));
            env.push(("GONGGA_SKILL_LIB".to_string(), prepared.gongga.clone()));
            env.push(("GONGGA_CLI".to_string(), prepared.gongga_cli()));
            env
        }
    };
    // The driver reports the install failures this generation recorded, beside the
    // set root it imports from.
    env.push((
        "UV_PROJECT_ENVIRONMENT".to_string(),
        prepared.environment.clone(),
    ));
    Ok(Kernel {
        program: prepared.python.clone(),
        args: vec![
            "-u".to_string(),
            "-m".to_string(),
            "gongga_repl".to_string(),
        ],
        env,
    })
}
