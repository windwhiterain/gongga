//! What the harness ships, and how a home reads it from the content repository.
//!
//! See `docs/notes/server-ship.md`.

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock, mpsc};

use serde::Deserialize;

use crate::fork::{Fork, Sync};

/// Where the content comes from, and which protocol this build reads.
///
/// # Invariant
///
/// No commit is named here: the newest one that speaks `protocol` is read, so content
/// moves by a restart rather than by a rebuild.
const MANIFEST: &str = include_str!("../ship.toml");

/// The file the content declares itself in, at the commit it is read from.
const DECLARATION: &str = "ship.toml";

/// Where a home keeps the content checkout: the files it reads, and nothing else.
const CHECKOUT: &str = "ship";

/// What an older build merged its own copies against; this build keeps no copies.
const BASE: &str = ".ship-base";

/// The commit those copies came from, recorded beside them.
const PIN_FILE: &str = ".ship-pin";

/// Where an older build installed the content's config in the home.
const OLD_CONFIG: &str = "config.toml";

/// Where it installed the Python surface.
const OLD_LIB: &str = "lib";

#[derive(Debug, Deserialize)]
struct Manifest {
    ship: Link,
}

/// Where the content comes from, and which protocol this build reads.
#[derive(Debug, Clone, Deserialize)]
pub struct Link {
    /// Where to fetch: any git URL, or a local checkout while developing.
    pub url: String,
    /// The content protocol this build reads.
    pub protocol: u32,
}

/// What the content says about itself: which protocol it is, and where its parts sit
/// in the checkout a home reads.
///
/// # Invariant
///
/// The mapping is content, not code. A retired path or a renamed skills root is a
/// fact about this repository's own history, and keeping it in the binary would mean a
/// rebuild for exactly the kind of edit this design exists to make free.
#[derive(Debug, Clone, Deserialize)]
pub struct Declared {
    /// The protocol this content speaks, which is how a commit is chosen.
    pub protocol: u32,
    /// The repository path that is a home's config.
    pub config: String,
    /// The repository path whose files are the Python surface.
    pub python: String,
    /// The repository path of the interactive Python project.
    pub ptc: String,
    #[serde(default)]
    skills: SkillRoots,
    /// The commands this content adds to a home's catalog, in the order it declares them.
    ///
    /// # Invariant
    ///
    /// Absent from a commit that declares none, which is why the list defaults: the
    /// mapping a protocol-12 commit carries is still this build's to read. The key is
    /// `[[command]]` -- one table per command, the way a TOML declares a list.
    #[serde(default, rename = "command")]
    pub commands: Vec<Command>,
}

/// One command the content declares: a function of one of its skills, published under a
/// name of its own.
///
/// # Invariant
///
/// Three words and no arguments. What a call carries is that function's signature, which
/// the contract answers when a manifest is asked for, so a declaration that listed
/// arguments too would be a second answer to a question Python already answers.
#[derive(Debug, Clone, Deserialize)]
pub struct Command {
    /// The name the command is published and called by.
    pub name: String,
    /// The id of the skill that implements it, as `ls_skill` prints one.
    pub skill: String,
    /// The function of that package to run.
    pub function: String,
}

/// One commit of the content, with what it declares.
#[derive(Debug, Clone)]
pub struct Content {
    /// The full sha a home reads, and the commit log lines name.
    pub commit: String,
    declared: Declared,
}

impl Content {
    /// The commands this commit declares; empty for one that declares none.
    pub fn commands(&self) -> &[Command] {
        &self.declared.commands
    }
}

/// Where each bucket of skills lives in the content.
#[derive(Debug, Clone, Default, Deserialize)]
struct SkillRoots {
    /// Where this repository keeps the skills it owns, one dir per skill.
    harness: String,
    /// Paths an older commit installed on the machine and this one does not, so their
    /// copies go.
    ///
    /// # Invariant
    ///
    /// Each one still names the path it was installed at, because that is where its
    /// files have to be found to be recognised as ours.
    #[serde(default)]
    retired: Vec<Retired>,
}

#[derive(Debug, Clone, Deserialize)]
struct Retired {
    /// The repository path, which no longer exists.
    path: String,
    /// Which root it was installed under.
    root: RetiredRoot,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum RetiredRoot {
    /// The machine's `~/.agents`, which is now the community clone's alone.
    Machine,
}

/// The manifest this build carries. A manifest that does not parse is a build bug,
/// not a runtime condition.
///
/// # Invariant
///
/// Two answers, most specific first: `GONGGA_SHIP_URL` (one run, one shell, what a
/// script and a test speak), then the compiled one. A home may name its own repository
/// as well, in its config; that one is applied where the fetch happens
/// (`follow`), because the config lives *inside* the checkout it would have to be
/// known before.
pub fn link() -> &'static Link {
    static LINK: OnceLock<Link> = OnceLock::new();
    LINK.get_or_init(|| {
        let mut link = match toml::from_str::<Manifest>(MANIFEST) {
            Ok(manifest) => manifest.ship,
            Err(e) => panic!("crates/server/ship.toml does not parse: {e}"),
        };
        if let Some(url) = std::env::var_os("GONGGA_SHIP_URL") {
            link.url = url.to_string_lossy().into_owned();
        }
        link
    })
}

/// Where this home's checkout fetches from: the repository its config names, else the
/// one this build carries.
fn url(named: Option<&str>) -> String {
    named
        .map(str::to_string)
        .unwrap_or_else(|| link().url.clone())
}

/// Where a home reads the content, and which commit it is reading.
///
/// # Invariant
///
/// Paths into the checkout, never copies: the files a home reads are the content's own,
/// so an edit there is an edit here, with nothing to install and nothing to converge.
#[derive(Debug, Clone)]
pub struct Paths {
    /// The file this home's config is: `<checkout>/<declared config>`.
    pub config: PathBuf,
    /// The directory holding one directory per skill: `<checkout>/<declared skills>`.
    pub skills: PathBuf,
    /// What `GONGGA_SKILL_LIB` names: `<checkout>/<declared python>`.
    pub python: PathBuf,
    /// The content commit the checkout is on.
    pub commit: String,
}

/// Where the machine's own skills are: the community clone's bucket.
#[derive(Debug, Clone)]
pub struct Roots {
    pub home: PathBuf,
    pub machine: PathBuf,
}

impl Roots {
    pub fn of(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            machine: machine_root(),
        }
    }
}

/// The machine's own agent directory, read where `agents::Roots` reads it.
///
/// # Invariant
///
/// One reader for the general layer: `GONGGA_AGENTS_HOME` moves both the walk and the
/// community links, so a test or a home that sets it sees one machine.
fn machine_root() -> PathBuf {
    crate::agents::Roots::of().private
}

/// The live answer; `None` until the first resolve.
static CONTENT: RwLock<Option<Result<Content, String>>> = RwLock::new(None);

/// The fetch `update` is making or has made.
///
/// # Invariant
///
/// One round trip at a time, shared: a caller that arrives mid-fetch waits on that
/// one. A finished fetch never blocks the next update -- SPEC's `## Filesystem
/// Refresh` says content arrives when `update_ship` is called, so an update after
/// newer content was published must reach the network again, not settle the
/// checkout the process started with.
static FETCH: OnceLock<Mutex<Fetch>> = OnceLock::new();

/// One process's fetch state: nothing yet, one in flight, or the last answer.
enum Fetch {
    Idle,
    Running(mpsc::Receiver<Result<(), String>>),
    Done(Result<(), String>),
}
/// The content this process reads, re-resolved when the checkout moves.
///
/// # Invariant
///
/// Live tracked: validation reads the working-tree declaration, and `update` replaces
/// this answer after its fetch and settle. One call gets one `Content`, so no reader holds
/// a reference into state another thread may replace.
pub fn content(home: &Path) -> anyhow::Result<Content> {
    let held = CONTENT.read().unwrap_or_else(|e| e.into_inner());
    if let Some(cached) = held.as_ref() {
        return cached.clone().map_err(|e| anyhow::anyhow!("{e}"));
    }
    drop(held);
    let fresh = resolve(home).map_err(|e| format!("{e:#}"));
    let mut held = CONTENT.write().unwrap_or_else(|e| e.into_inner());
    held.get_or_insert(fresh)
        .clone()
        .map_err(|e| anyhow::anyhow!("{e}"))
}

/// The commit `update` resolved, when it has supplied one.
pub fn resolved_commit() -> Option<String> {
    CONTENT
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|resolved| resolved.as_ref().ok())
        .map(|content| content.commit.clone())
        .filter(|commit| !commit.is_empty())
}

/// Replaces the live answer after the checkout has been moved to it.
fn set_content(fresh: Content) {
    *CONTENT.write().unwrap_or_else(|e| e.into_inner()) = Some(Ok(fresh));
}

/// The checkout this build reads from, for a home.
pub fn checkout(home: &Path) -> PathBuf {
    home.join(CHECKOUT)
}

/// Where this home's own skills are read: the content's tree, in place.
pub fn skills(home: &Path) -> PathBuf {
    mapped(home, |declared| &declared.skills.harness, "skills")
}

/// What `GONGGA_SKILL_LIB` names: the content's Python surface, in place.
pub fn python(home: &Path) -> PathBuf {
    mapped(home, |declared| &declared.python, "python")
}

/// The interactive Python project, relative to the home it starts in.
pub fn ptc(home: &Path) -> PathBuf {
    mapped(home, |declared| &declared.ptc, "skills/ptc")
}

/// The file this home's config is.
pub fn config(home: &Path) -> PathBuf {
    mapped(home, |declared| &declared.config, CONFIG_AT_REST)
}

/// The file this home's config is, asked without resolving the content.
///
/// # Invariant
///
/// The name this mapping has always had, under the checkout: a start that cannot read
/// the content cannot read the declaration either, and it must not ask -- asking is
/// what sent it to the fetch this function serves.
fn config_at_rest(home: &Path) -> PathBuf {
    checkout(home).join(CONFIG_AT_REST)
}

/// Where the config has always been, for a reader that cannot be told otherwise.
const CONFIG_AT_REST: &str = "config/config.toml";

/// One path the content declares, under the checkout.
///
/// # Invariant
///
/// The declaration is read while the content resolves, so a home that never resolved
/// answers with the name this mapping has always had: nothing can be copied out of a
/// content that was never read, and a path that is wrong is refused by `paths_of`
/// before any of it is used.
fn mapped(home: &Path, of: fn(&Declared) -> &str, otherwise: &str) -> PathBuf {
    let declared = content(home)
        .map(|content| of(&content.declared).to_string())
        .unwrap_or_else(|_| otherwise.to_string());
    let rel = safe_relpath(&declared).unwrap_or_else(|| PathBuf::from(otherwise));
    checkout(home).join(rel)
}

/// Reads and validates the checkout this home already has, without writing to it.
///
/// # Invariant
///
/// No clone, adopt, fetch, checkout or tidy runs here. A failure is handed to `update`
/// by the caller only when update may recover it; a valid checkout returns immediately.
pub fn validate(home: &Path) -> anyhow::Result<Paths> {
    let _ = ROOTS.set(Roots::of(home));
    let fork = Fork::at(&checkout(home));
    let content = resolve(home)?;
    let paths = paths_of(&fork, &content)?;
    set_content(content);
    Ok(paths)
}

/// The same read-only question `--check-config` asks before a handover.
pub fn inspect(home: &Path) -> anyhow::Result<Paths> {
    validate(home)
}

/// Brings this home's content current, then leaves the live answer on that commit.
///
/// # Invariant
///
/// This is the only writing path: clone, point, fetch, settle and tidy all live here.
/// The server calls it in the background after validation, or synchronously only when
/// validation failed and this update may make the home readable.
///
/// # Invariant
///
/// A build reads the newest commit at its exact protocol. A fetched tip that speaks
/// another protocol is never adopted and never a refusal by itself: the checkout is
/// reset onto the newest commit of this build's protocol along the fetched official
/// history, so a home a newer build left on its protocol still starts here. A history
/// with no commit at this protocol is the refusal.
pub fn update(home: &Path, named: Option<&str>) -> anyhow::Result<Paths> {
    let _ = ROOTS.set(Roots::of(home));
    let fork = Fork::at(&checkout(home));
    let named = named
        .map(str::to_string)
        .or_else(|| crate::config::ship_url_of(&config_at_rest(home)));
    let url = url(named.as_deref());
    if !fork.exists() {
        match fork.ensure(&[url.clone()])? {
            Sync::Foreign => anyhow::bail!(
                "{} is not a clone, so it is not the shipped content; move it away and \\\n                 start again",
                fork.dir().display()
            ),
            _ => tracing::info!("content: this home had no checkout, and one is cloned into it"),
        }
    }
    start_fetch(home, fork.clone(), &url);
    fetched().map_err(|why| anyhow::anyhow!("the content fetch failed: {why}"))?;
    let tip = fork.remote_official().ok_or_else(|| {
        anyhow::anyhow!(
            "{} holds no fetched official commit to read",
            fork.dir().display()
        )
    })?;
    let tip_declared = declared_at(&fork, &tip)?;
    let build_protocol = link().protocol;
    fork.refuse_ahead()?;
    let content = if tip_declared.protocol == build_protocol {
        let state = fork.advance()?;
        if state == Sync::Conflicted {
            tracing::error!(
                fork = %fork.dir().display(),
                "the personal branch was not rebased; the checkout keeps the content it had"
            );
        }
        resolve_current(&fork)?
    } else {
        let content = content_for(&fork, &tip, tip_declared.protocol, build_protocol)?;
        tracing::info!(
            content = %content.commit.get(..10).unwrap_or(content.commit.as_str()),
            tip = %tip.get(..10).unwrap_or(tip.as_str()),
            tip_protocol = tip_declared.protocol,
            build_protocol,
            "content: the fetched tip speaks another protocol; the checkout stands on the \
             newest commit of this build's protocol"
        );
        content
    };
    settle(&fork, &content.commit)?;
    let paths = paths_of(&fork, &content)?;
    tidy(home, &paths, &content);
    set_content(content);
    tracing::info!(
        content = %paths.commit.get(..10).unwrap_or(paths.commit.as_str()),
        config = %paths.config.display(),
        skills = %paths.skills.display(),
        python = %paths.python.display(),
        "content: this home reads the checkout in place"
    );
    Ok(paths)
}

/// The content a start reads when the fetched tip speaks another protocol.
///
/// # Invariant
///
/// A personal branch that speaks this protocol is the home's content and is read as it
/// stands; the official branch is a mirror and never moves to a personal commit.
/// Otherwise the official branch is reset to the newest commit of this protocol in the
/// fetched history. None at this protocol is a refusal: a mismatch never starts here.
fn content_for(
    fork: &Fork,
    tip: &str,
    tip_protocol: u32,
    build_protocol: u32,
) -> anyhow::Result<Content> {
    if let Some(personal) = fork.branch_commit(crate::fork::PERSONAL)
        && protocol_at(fork, &personal) == Some(build_protocol)
    {
        let declared = declared_at(fork, &personal)?;
        return Ok(Content {
            commit: personal,
            declared,
        });
    }
    let Some(target) = newest_at(fork, tip, build_protocol) else {
        anyhow::bail!(
            "{}: the fetched tip {tip} speaks protocol {tip_protocol}, and no commit in its \
             history speaks protocol {build_protocol}, which this build reads; content protocol \
             must match exactly",
            fork.dir().display()
        );
    };
    fork.align_official(&target)?;
    let declared = declared_at(fork, &target)?;
    Ok(Content {
        commit: target,
        declared,
    })
}

/// The newest commit on the official history at `tip` that speaks `protocol`.
///
/// # Invariant
///
/// The tip is read first: a tip this build reads costs one blob read and no walk. Else
/// the first-parent line -- the branch the content publishes on -- is walked back to the
/// first commit whose `ship.toml` declares `protocol`; `None` when no commit on it does.
fn newest_at(fork: &Fork, tip: &str, protocol: u32) -> Option<String> {
    if protocol_at(fork, tip) == Some(protocol) {
        return Some(tip.to_string());
    }
    let out = crate::fork::git(fork.dir(), &["rev-list", "--first-parent", tip]);
    if !out.status.success() {
        tracing::warn!(
            fork = %fork.dir().display(),
            error = %String::from_utf8_lossy(&out.stderr).trim(),
            "content: the history of the fetched tip cannot be read"
        );
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .find(|commit| protocol_at(fork, commit) == Some(protocol))
        .map(str::to_string)
}

/// The protocol a commit's `ship.toml` declares; `None` when it carries none or it does
/// not parse.
fn protocol_at(fork: &Fork, commit: &str) -> Option<u32> {
    let bytes = fork.blob(commit, DECLARATION)?;
    toml::from_str::<Declared>(&String::from_utf8_lossy(&bytes))
        .ok()
        .map(|declared| declared.protocol)
}

/// Starts a fetch unless one is in flight; a finished one is replaced.
///
/// # Invariant
///
/// Callers share the in-flight round trip through `fetched`. The caller decides
/// whether to wait: normal startup does not, while a failed validation awaits the
/// update it needs.
fn start_fetch(home: &Path, fork: Fork, url: &str) {
    let slot = FETCH.get_or_init(|| Mutex::new(Fetch::Idle));
    let mut held = slot.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(*held, Fetch::Running(_)) {
        return;
    }
    if point(home, &fork, url).is_err() || !fork.exists() {
        // Nothing to fetch: the answer is given, so nobody waits for one.
        *held = Fetch::Done(Ok(()));
        return;
    }
    let (tx, rx) = mpsc::sync_channel(1);
    *held = Fetch::Running(rx);
    let started = std::thread::Builder::new()
        .name("ship-fetch".to_string())
        .spawn(move || {
            let _ = tx.send(fork.fetch().map_err(|e| format!("{e:#}")));
        });
    if let Err(e) = started {
        *held = Fetch::Done(Err(format!("the content fetch could not start: {e}")));
    }
}

/// The answer of the fetch this update shares, waiting for it if it is in flight.
///
/// # Invariant
///
/// The lock is held across the wait, so a second caller blocks here and then reads
/// the same answer instead of starting a second round trip for one update.
fn fetched() -> Result<(), String> {
    let slot = FETCH.get_or_init(|| Mutex::new(Fetch::Idle));
    let mut held = slot.lock().unwrap_or_else(|e| e.into_inner());
    match std::mem::replace(&mut *held, Fetch::Idle) {
        Fetch::Done(answer) => {
            *held = Fetch::Done(answer.clone());
            answer
        }
        Fetch::Running(rx) => {
            let answer = rx
                .recv()
                .unwrap_or_else(|_| Err("the content fetch ended without an answer".to_string()));
            *held = Fetch::Done(answer.clone());
            answer
        }
        Fetch::Idle => Err("the content fetch was never started".to_string()),
    }
}

/// Reads only the working tree's declaration; commit identity belongs to `update`.
fn resolve(home: &Path) -> anyhow::Result<Content> {
    let fork = Fork::at(&checkout(home));
    let declared = disk_declared(&fork)?;
    let protocol = link().protocol;
    if declared.protocol != protocol {
        anyhow::bail!(
            "{} speaks protocol {}, and this build reads {protocol}; ship update can recover it",
            fork.dir().display(),
            declared.protocol
        );
    }
    Ok(Content {
        commit: String::new(),
        declared,
    })
}

/// The declaration the working tree actually presents to its readers.
fn disk_declared(fork: &Fork) -> anyhow::Result<Declared> {
    let path = fork.dir().join(DECLARATION);
    let text = std::fs::read_to_string(&path)
        .map_err(|error| anyhow::anyhow!("reading {}: {error}", path.display()))?;
    toml::from_str(&text)
        .map_err(|error| anyhow::anyhow!("{} does not parse: {error}", path.display()))
}

/// Git-based resolution used only by `update`, after its fetch has answered.
fn resolve_current(fork: &Fork) -> anyhow::Result<Content> {
    let link = link();
    let tip = fork.content().ok_or_else(|| {
        anyhow::anyhow!(
            "{} holds no branch to take content from, so protocol {} cannot be read",
            fork.dir().display(),
            link.protocol
        )
    })?;
    let declared = declared_at(fork, &tip)?;
    if declared.protocol != link.protocol {
        anyhow::bail!(
            "{} speaks protocol {}, and this build reads {protocol}; content protocol must \
             match exactly",
            fork.dir().display(),
            declared.protocol,
            protocol = link.protocol
        );
    }
    Ok(Content {
        commit: tip,
        declared,
    })
}

/// Where this home reads the content this commit describes, refusing a checkout that
/// cannot serve one part of it.
///
/// # Invariant
///
/// A home is no longer self-contained: its prose, its skills and its Python surface are
/// the checkout's files. So a checkout missing any of them is a refusal that names the
/// path -- never a server that starts and cannot say where its config went.
fn paths_of(fork: &Fork, content: &Content) -> anyhow::Result<Paths> {
    let declared = &content.declared;
    let config = inside(fork, &declared.config, "config")?;
    let skills = inside(fork, &declared.skills.harness, "skills")?;
    let python = inside(fork, &declared.python, "python")?;
    let ptc = inside(fork, &declared.ptc, "ptc")?;
    for (what, at) in [
        ("config", &config),
        ("skills", &skills),
        ("python", &python),
        ("ptc", &ptc),
    ] {
        if std::fs::symlink_metadata(at).is_err() {
            anyhow::bail!(
                "the content at {} declares its {what} at {}, and nothing is there: this \
                 home has no {what} to read",
                content.commit,
                at.display()
            );
        }
    }
    Ok(Paths {
        config,
        skills,
        python,
        commit: content.commit.clone(),
    })
}

/// One declared path, under the checkout, refusing one that climbs out of it.
fn inside(fork: &Fork, declared: &str, what: &str) -> anyhow::Result<PathBuf> {
    let rel = safe_relpath(declared).ok_or_else(|| {
        anyhow::anyhow!(
            "the content declares its {what} at {declared:?}, which is not a path inside the \
             checkout {}",
            fork.dir().display()
        )
    })?;
    Ok(fork.dir().join(rel))
}

/// Puts the checkout's working tree on the commit this build reads.
///
/// # Invariant
///
/// Nothing is copied, so the checkout *is* what a home reads, and it has to stand on the
/// resolved commit. A start that finds it already there runs no git; when it does not,
/// git moves the tree, onto the branch that names that commit or detached when none does.
/// Work in the tree that would have to go is a refusal: it is the reader's.
fn settle(fork: &Fork, commit: &str) -> anyhow::Result<()> {
    if fork.head().as_deref() == Some(commit) {
        return Ok(());
    }
    let branch = [crate::fork::PERSONAL, crate::fork::OFFICIAL]
        .into_iter()
        .find(|name| fork.branch_commit(name).as_deref() == Some(commit));
    let out = crate::fork::git(fork.dir(), &["checkout", "-q", branch.unwrap_or(commit)]);
    if !out.status.success() {
        anyhow::bail!(
            "the checkout {} is not on commit {commit}, which is the content this build reads, \
             and moving it there failed: {}",
            fork.dir().display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    tracing::info!(
        checkout = %fork.dir().display(),
        commit = %commit,
        branch = ?branch,
        "content: the checkout moved to the commit this build reads"
    );
    Ok(())
}

/// Points an existing checkout's `origin` at the repository this home names.
///
/// # Invariant
///
/// The commits, the personal branch and the working tree stay this home's own; only
/// where the next fetch reads from moves. Nothing is written when it already agrees.
fn point(home: &Path, fork: &Fork, url: &str) -> anyhow::Result<()> {
    if !fork.exists() {
        return Ok(());
    }
    let current = crate::fork::git(fork.dir(), &["remote", "get-url", "origin"]);
    let named = String::from_utf8_lossy(&current.stdout).trim().to_string();
    if current.status.success() && named == url {
        return Ok(());
    }
    tracing::info!(
        home = %home.display(),
        from = %named,
        to = %url,
        "content: the checkout's origin follows this home's config"
    );
    crate::fork::git_ok(fork.dir(), &["remote", "set-url", "origin", url])
}

/// What one commit declares about itself.
fn declared_at(fork: &Fork, commit: &str) -> anyhow::Result<Declared> {
    let bytes = fork.blob(commit, DECLARATION).ok_or_else(|| {
        anyhow::anyhow!(
            "commit {commit} of {} does not carry {DECLARATION}, so it cannot say where its \
             content belongs",
            fork.dir().display()
        )
    })?;
    toml::from_str(&String::from_utf8_lossy(&bytes))
        .map_err(|e| anyhow::anyhow!("{DECLARATION} at {commit} does not parse: {e}"))
}

/// Takes away what an older build copied into this home.
///
/// # Invariant
///
/// Bytes are the test, because provenance is not on disk: a file goes only when it is
/// the content's own copy, and a skill directory only when every file in it is. A copy
/// that differs -- an older protocol's, or one somebody edited -- stays where it is and
/// is named in the log. A name the content never shipped is never looked at at all.
fn tidy(home: &Path, paths: &Paths, content: &Content) {
    // An older build's own three names: not the content's bytes to compare with.
    crate::retired_python::retire(home);
    // The two records an older build merged its copies against: nothing reads them now.
    let (base, pin) = (home.join(BASE), home.join(PIN_FILE));
    let recorded =
        std::fs::symlink_metadata(&base).is_ok() || std::fs::symlink_metadata(&pin).is_ok();
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_file(&pin);
    if recorded {
        tracing::info!(
            home = %home.display(),
            "content: the merge base an older build kept is gone; a home's files are the \
             checkout's own"
        );
    }
    let copy = home.join(OLD_CONFIG);
    if let Ok(found) = std::fs::read(&copy) {
        if same_bytes(&paths.config, &found) {
            let _ = std::fs::remove_file(&copy);
            tracing::info!(
                removed = %copy.display(),
                config = %paths.config.display(),
                "content: the config an older build copied here is gone"
            );
        } else {
            tracing::warn!(
                kept = %copy.display(),
                config = %paths.config.display(),
                "an older build copied a config here and it differs from the content's, so it \
                 is kept and read by nobody: this home's config is the content's own file"
            );
        }
    }
    let lib = home.join(OLD_LIB);
    if let Ok(entries) = std::fs::read_dir(&lib) {
        for entry in entries.flatten() {
            let at = entry.path();
            let Some(name) = at.file_name() else {
                continue;
            };
            let theirs = paths.python.join(name);
            let Ok(found) = std::fs::read(&at) else {
                continue;
            };
            if same_bytes(&theirs, &found) {
                let _ = std::fs::remove_file(&at);
                tracing::info!(removed = %at.display(), "content: the copy an older build put here is gone");
            } else if std::fs::symlink_metadata(&theirs).is_ok() {
                tracing::warn!(
                    kept = %at.display(),
                    python = %paths.python.display(),
                    "an older build put a file here that differs from the content's, so it is \
                     kept and read by nobody: the Python surface is the content's own directory"
                );
            }
        }
        // Only an empty `lib` goes: whatever else is there is somebody's.
        let _ = std::fs::remove_dir(&lib);
    }
    // A path an earlier commit installed on the machine, which this content no longer has.
    for old in content
        .declared
        .skills
        .retired
        .iter()
        .filter(|old| old.root == RetiredRoot::Machine)
    {
        retire(&machine_root(), &old.path);
    }
}

/// Whether a file holds exactly these bytes, which is what makes it a copy of ours.
fn same_bytes(at: &Path, bytes: &[u8]) -> bool {
    std::fs::read(at).ok().as_deref() == Some(bytes)
}

/// Takes away a path an earlier commit installed, which this content no longer has.
///
/// # Invariant
///
/// The directory goes whole, at the path the content named: there is nothing to compare
/// its files with, and a copy left behind shadows the community clone's skill of the same
/// name forever, since `agents::link_skills` never replaces a name it finds. A link goes
/// as a link: the directory behind it is not this install's.
fn retire(root: &Path, path: &str) {
    let Some(rel) = safe_relpath(path) else {
        tracing::warn!(path = %path, "a retired path is not a path under a root; skipped");
        return;
    };
    let at = root.join(rel);
    if std::fs::symlink_metadata(&at).is_err() {
        return;
    }
    let outcome = std::fs::remove_dir(&at)
        .or_else(|_| std::fs::remove_dir_all(&at))
        .or_else(|_| std::fs::remove_file(&at));
    match outcome {
        Ok(()) => tracing::info!(
            removed = %at.display(),
            "content: an earlier commit installed this and the content no longer has it, so \
             its copies go"
        ),
        Err(error) => tracing::warn!(
            path = %at.display(),
            %error,
            "content: a retired path could not be removed"
        ),
    }
}

/// Where one repository path belongs under a root, refusing anything that climbs.
///
/// # Safety
///
/// The path is read out of a repository someone else pushed to, so `..`, an absolute
/// root and a drive prefix are refused rather than joined.
fn safe_relpath(path: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    let normal = Path::new(path);
    if normal.is_absolute() {
        return None;
    }
    for part in normal.components() {
        match part {
            Component::Normal(name) => out.push(name),
            // A drive letter, a root and a `..` are all "somewhere else".
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => return None,
            Component::CurDir => {}
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// The roots this process read content from.
static ROOTS: OnceLock<Roots> = OnceLock::new();

/// Where the skills are: the roots of the last resolve, or the home this process would
/// have used if it resolved none.
pub fn roots() -> &'static Roots {
    ROOTS.get_or_init(|| {
        let home = std::env::var_os("GONGGA_HOME")
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|home| home.join(".gongga")))
            .unwrap_or_else(|| PathBuf::from(".gongga"));
        Roots::of(&home)
    })
}
