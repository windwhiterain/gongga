//! Self-evolution: the `evolve` command and the waiter mode. See `DESIGN.md` §10
//! and `docs/notes/server-evolve.md`.
//!
//! # Invariant
//!
//! The safe order never changes: a successor is proved on a disposable snapshot
//! of the home (`--dry-run`) and proven alive outside this server's job *before*
//! anything cancels the old server. A failed handover costs nothing; the old
//! server keeps the home and the turn keeps running.
//!
//! # Invariant
//!
//! One handover at a time: the lease is an atomic `mkdir` directory, held from
//! `stage` until the successor binds; only the newest stage (`evolve-current`)
//! may take the home, and a superseded waiter leaves instead of racing the
//! port. The phase file is the baton; home is taken only while the owning
//! window lives and the swap recorded `committed`.
//!
//! # Invariant
//!
//! `stage` and `swap` answer a receipt before their work runs; the outcome is
//! noticed to the calling session (the ordinary message branch,
//! `deliver_injected`). What the arguments and the files decide -- the lease,
//! the pointer, a missing stage -- is still the answer itself. `status` and
//! `clean` answer directly: neither builds nor waits.

pub mod waiter;

pub(crate) mod os;
mod snapshot;
mod stage;
mod status;
mod swap;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::commands::{Dispatch, Origin, Outcome};

/// The handover's scratch beside a checkout: stages, manifests, the pointer,
/// the lease.
///
/// # Invariant
///
/// Per worktree, never shared: two checkouts on one machine must not share a
/// pointer or a lease (`AGENTS.md`: each worktree keeps its own home). The
/// `GONGGA_EVOLVE_RUN` seam exists for the self-test, which drives `clean`
/// against a directory of its own.
pub(crate) struct Run {
    dir: PathBuf,
}

impl Run {
    fn new(root: &Path) -> Self {
        let dir = std::env::var_os("GONGGA_EVOLVE_RUN")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join(".dev"));
        Self { dir }
    }

    /// The scratch a manifest lives in: the waiter reads it from the
    /// manifest's path, not the environment.
    pub(crate) fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn dir(&self) -> &Path {
        &self.dir
    }

    fn current(&self) -> PathBuf {
        self.dir.join("evolve-current")
    }

    fn lease(&self) -> PathBuf {
        self.dir.join("evolve-lease")
    }

    fn manifest(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("evolve-{stamp}.txt"))
    }

    fn stage_dir(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("evolve-{stamp}"))
    }

    fn args_file(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("evolve-{stamp}-args"))
    }

    fn pid_file(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("evolve-{stamp}-launch.pid"))
    }

    fn beat_file(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("evolve-{stamp}-launch.beat"))
    }

    fn outside_file(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("evolve-{stamp}-launch.outside"))
    }

    fn served_file(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("evolve-{stamp}-launch.served"))
    }

    fn check_home(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("evolve-{stamp}-check-home"))
    }

    fn dry_log(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("evolve-{stamp}-dry-run.log"))
    }

    fn receipt_file(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("evolve-{stamp}-receipt.json"))
    }

    fn phase_file(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("evolve-{stamp}-phase.json"))
    }

    fn read_current(&self) -> Option<String> {
        std::fs::read_to_string(self.current())
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    }
}

/// A stage manifest: `key=value` lines, bash-era compatible, so `clean` reaps
/// both eras.
#[derive(Default)]
pub(crate) struct Manifest {
    fields: BTreeMap<String, String>,
}

impl Manifest {
    fn read(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let mut fields = BTreeMap::new();
        for line in text.lines() {
            // Values may contain `=`; only the first one separates.
            if let Some((key, value)) = line.split_once('=') {
                fields.insert(key.to_string(), value.to_string());
            }
        }
        Some(Self { fields })
    }

    fn write(&self, path: &Path) -> std::io::Result<()> {
        let mut text = String::new();
        for (key, value) in &self.fields {
            text.push_str(key);
            text.push('=');
            text.push_str(value);
            text.push('\n');
        }
        std::fs::write(path, text)
    }

    fn set(&mut self, key: &str, value: impl Into<String>) {
        self.fields.insert(key.to_string(), value.into());
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(String::as_str)
    }

    fn pid(&self, key: &str) -> Option<u32> {
        self.get(key)?.trim().parse().ok().filter(|pid| *pid != 0)
    }

    fn text(&self) -> String {
        let mut text = String::new();
        for (key, value) in &self.fields {
            text.push_str(&format!("{key}={value}\n"));
        }
        text
    }
}

/// Which processes a handover replaces. `ui` includes `client`.
#[derive(Clone, Copy, Default)]
pub(crate) struct Parts {
    server: bool,
    client: bool,
    ui: bool,
}

impl Parts {
    /// What one part name selects, as the manifest's string and the argument's list
    /// both spell it.
    fn add(&mut self, part: &str) -> Result<(), String> {
        match part {
            "server" => self.server = true,
            "client" => self.client = true,
            "ui" => {
                self.ui = true;
                self.client = true;
            }
            other => {
                return Err(format!(
                    "evolve does not know part {other:?}; choose server,client,ui"
                ));
            }
        }
        Ok(())
    }

    fn processes(&self) -> Result<(), String> {
        if !self.server && !self.client {
            return Err("evolve --parts must select at least one part".into());
        }
        Ok(())
    }

    /// The parts a stored manifest states, comma-separated.
    fn parse(stated: &str) -> Result<Self, String> {
        let mut parts = Self::default();
        for part in stated.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            parts.add(part)?;
        }
        parts.processes()?;
        Ok(parts)
    }

    /// The `parts` argument of a call: `list["server" | "client" | "ui"]`.
    ///
    /// # Invariant
    ///
    /// One part name per element, and omitted is `server`. An element outside the
    /// set is refused here with the same three names the literal type publishes.
    pub(crate) fn of_args(args: &protocol::Args) -> Result<Self, String> {
        let Some(value) = args.value("parts") else {
            return Self::parse("server");
        };
        let serde_json::Value::Array(items) = value else {
            return Err(format!(
                "evolve --parts takes a list of part names, not {value}"
            ));
        };
        let mut parts = Self::default();
        for item in items {
            let Some(name) = item.as_str() else {
                return Err(format!("evolve --parts takes part names, not {item}"));
            };
            parts.add(name)?;
        }
        parts.processes()?;
        Ok(parts)
    }

    fn selected(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.server {
            names.push("server");
        }
        if self.client {
            names.push("client");
        }
        if self.ui {
            names.push("ui");
        }
        names
    }

    fn stated(&self) -> String {
        self.selected().join(",")
    }
}

/// The repo root above a directory: the first `Cargo.toml` found walking up.
///
/// # Invariant
///
/// Found by walking, never by counting `../`: a session's cwd may sit at any
/// depth inside its checkout, and a depth written into code breaks the first
/// time the layout moves.
fn root_of(start: &Path) -> Option<PathBuf> {
    let mut dir = start.to_path_buf();
    loop {
        if dir.join("Cargo.toml").is_file() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// The checkout a handover builds: `root` names a directory in it, and the
/// first `Cargo.toml` above it is the root.
///
/// # Invariant
///
/// The checkout is stated by the caller and never inferred from a session's
/// working directory: one server serves every session, whose cwd is a workspace
/// of its own, and a handover must build the tree its caller means.
fn checkout_of(args: &protocol::Args) -> Result<PathBuf, String> {
    let stated = args.word("root").map(str::trim).unwrap_or("");
    if stated.is_empty() {
        return Err("needs `root`: the checkout directory to build and stage from".into());
    }
    root_of(Path::new(stated))
        .ok_or_else(|| format!("no Cargo.toml above the stated root {stated:?}"))
}

/// A stage's name: `YYYYmmdd-HHMMSS` in UTC, sortable and human-readable.
fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    let rem = secs % 86_400;
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// The civil date of days since 1970-01-01 (Hinnant's `civil_from_days`,
/// proleptic Gregorian).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (year + i64::from(month <= 2), month, day)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Whether a lease is still somebody's: a live waiter, a running task, or a
/// stage awaiting its swap.
///
/// # Invariant
///
/// `lease/pid` is the server process that ran `stage`; it never proves a task is
/// still running on its own. A live waiter holds the lease, a terminal phase
/// (`failed`/`settled`) never does, a build holds it while `pid` lives and no
/// manifest exists, and a staged manifest awaits `swap` until a swap starts.
fn lease_live(run: &Run) -> bool {
    let holder = std::fs::read_to_string(run.lease().join("stamp"))
        .ok()
        .map(|text| text.trim().to_string())
        .unwrap_or_default();
    if holder.is_empty() {
        return false;
    }
    let pid = std::fs::read_to_string(run.lease().join("pid"))
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let waiter = std::fs::read_to_string(run.pid_file(&holder))
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(0);
    if os::alive(waiter) {
        return true;
    }
    if let Some(phases) = protocol::evolve::read_phase(&run.phase_file(&holder))
        && (phases.reached(protocol::evolve::HandoffPhase::Failed)
            || phases.reached(protocol::evolve::HandoffPhase::Settled))
    {
        return false;
    }
    if !run.manifest(&holder).is_file() {
        return os::alive(pid);
    }
    if run.read_current().as_deref() == Some(holder.as_str())
        && !run.outside_file(&holder).exists()
        && !run.pid_file(&holder).exists()
        && !run.beat_file(&holder).exists()
        && protocol::evolve::read_phase(&run.phase_file(&holder)).is_none()
    {
        return true;
    }
    os::alive(pid)
}

/// Takes the lease for `stamp`, or says who holds it.
///
/// # Invariant
///
/// One handover at a time. A holder is whoever is alive for it -- the staging
/// call, or the successor it left waiting -- and a lease whose holders are all
/// gone is taken over with a word rather than blocking a later agent forever.
fn take_lease(run: &Run, stamp: &str) -> Result<(), String> {
    std::fs::create_dir_all(run.dir())
        .map_err(|e| format!("creating {}: {e}", run.dir().display()))?;
    match std::fs::create_dir(run.lease()) {
        Ok(()) => {}
        Err(_) => {
            let holder = std::fs::read_to_string(run.lease().join("stamp"))
                .ok()
                .map(|text| text.trim().to_string())
                .unwrap_or_default();
            if lease_live(run) {
                return Err(format!(
                    "another handover is in flight: stage {holder}. Two agents must not \
                     evolve at once -- `evolve status` shows it, `evolve swap {holder}` \
                     applies it if it is yours, `evolve clean` ends it if abandoned"
                ));
            }
            let _ = std::fs::remove_dir_all(run.lease());
            std::fs::create_dir(run.lease()).map_err(|e| format!("taking the lease: {e}"))?;
        }
    }
    std::fs::write(run.lease().join("stamp"), format!("{stamp}\n"))
        .map_err(|e| format!("writing the lease stamp: {e}"))?;
    std::fs::write(run.lease().join("pid"), format!("{}\n", std::process::id()))
        .map_err(|e| format!("writing the lease pid: {e}"))?;
    Ok(())
}

fn lease_holder(run: &Run) -> Option<String> {
    std::fs::read_to_string(run.lease().join("stamp"))
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// Whether a candidate pid is the server, or the process it hangs from.
///
/// # Invariant
///
/// A kill aimed at either takes the server with it, so no verb here may choose
/// one. On Windows the waiter spawns the successor and exits, so the server's
/// parent is usually gone; on unix `exec` keeps the waiter's pid as the
/// server's own. Both shapes are covered by the two facts that are answerable.
fn same_as_server(candidate: u32, server_pid: u32) -> bool {
    server_pid != 0
        && (candidate == server_pid || crate::process::parent_of(server_pid) == Some(candidate))
}

/// The live TUI that owns the window's client pipes, resolved from any layer.
///
/// # Invariant
///
/// A live `gongga-tui` whose direct OS parent is also `gongga-tui` is a UI
/// handoff successor, not a second window: its parent only supervises the
/// console. Walk down only over `gongga-tui` children from one snapshot; two
/// live TUI children at one layer is ambiguous and refused, never guessed. The
/// answered pid is alive and `gongga-tui`.
pub(crate) fn active_tui_owner(owner: u32) -> Result<u32, String> {
    if !os::alive(owner) {
        return Err(format!("owner pid {owner} is not alive"));
    }
    if !is_tui(owner) {
        return Err(format!(
            "owner pid {owner} is {}, not gongga-tui",
            os::image(owner).unwrap_or_else(|| "unknown".into())
        ));
    }
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (pid, parent) in crate::process::pairs() {
        children.entry(parent).or_default().push(pid);
    }
    let mut visited = std::collections::BTreeSet::from([owner]);
    let mut current = owner;
    loop {
        let tui_children: Vec<u32> = children
            .get(&current)
            .into_iter()
            .flatten()
            .filter(|pid| is_tui(**pid))
            .copied()
            .collect();
        if tui_children.is_empty() {
            return Ok(current);
        }
        if tui_children.len() > 1 {
            return Err(format!(
                "TUI pid {current} has multiple live TUI successor children ({tui_children:?}); \
                 refusing to guess the owner"
            ));
        }
        let next = tui_children[0];
        if !visited.insert(next) {
            return Err(format!("TUI successor chain loops at pid {next}"));
        }
        current = next;
    }
}

fn is_tui(pid: u32) -> bool {
    os::alive(pid)
        && matches!(
            os::image(pid).as_deref(),
            Some("gongga-tui" | "gongga-tui.exe")
        )
}

/// The pid holding the home's claim, when it is alive.
fn running_pid(home: &Path) -> Option<u32> {
    let pid = std::fs::read_to_string(home.join("server.lock"))
        .ok()?
        .trim()
        .parse::<u32>()
        .ok()?;
    os::alive(pid).then_some(pid)
}

/// Free space on the volume holding a directory. Every verb reports it before
/// the build.
fn disk_line(label: &str, dir: &Path) -> String {
    match os::disk_free(dir) {
        Some((free, total)) if total > 0 => format!(
            "{label} (free {} of {}, {}% used)",
            humansize(free),
            humansize(total),
            (total - free) * 100 / total
        ),
        _ => label.to_string(),
    }
}

fn humansize(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}{}", UNITS[unit])
    } else {
        format!("{value:.1}{}", UNITS[unit])
    }
}

/// The session a verb's outcome is noticed to, or the sentence a call that names none gets.
///
/// # Invariant
///
/// A heavy verb answers a receipt and reports its outcome later, so the outcome
/// needs an addressee: the session the call ran from, never a guess. The same
/// door `subscribe` takes -- a call that names none is refused rather than left
/// with an outcome nobody is told.
fn calling_session(origin: &Origin, verb: &str) -> Result<String, Outcome> {
    match origin.session() {
        Some(session) => Ok(session.to_string()),
        None => Err(Outcome::err(format!(
            "evolve {verb} reports its outcome to the calling session and this call names \
             none: run it from a session's shell, where `$GONGGA_SESSION` is set"
        ))),
    }
}

/// Notices one background verb's outcome to the session that asked.
///
/// # Invariant
///
/// The outcome travels the ordinary message branch, the same door a channel's end
/// and a detached job's end take: an idle session wakes for it, a busy one reads
/// it at its next step boundary. `continue_turn = false` is for the outcome a
/// cancel is about to interrupt: the row is written before the cancel, and the
/// successor's resume reads it, so no turn is started only to be cut.
async fn notice(d: &Dispatch, session: &str, text: String, continue_turn: bool) {
    if let Err(why) =
        crate::commands::deliver_injected_with_render(d, session, text, continue_turn, None).await
    {
        tracing::warn!(
            session, error = %why,
            "could not notice the evolve outcome to the session that asked"
        );
    }
}

/// Notices a handoff's settled phase from the successor server.
///
/// # Invariant
///
/// The successor reads the baton once after it binds, writes `settled` (never
/// rewriting a failure already recorded as settled) and notifies the session
/// the swap recorded; a session-less handoff (a pre-phase swap) still records
/// the settled step without a notice. No wire message is added.
///
/// # Invariant
///
/// A client/UI handoff whose server the window stopped has no swap worker left
/// to report the outcome or release the lease, so this successor server does
/// both: it is the terminal owner of the handoff the baton names.
pub(crate) async fn notice_settled(d: &Dispatch, phase_path: &std::path::Path) {
    let Some(phases) = protocol::evolve::read_phase(phase_path) else {
        return;
    };
    release_lease(phase_path);
    if phases.reached(protocol::evolve::HandoffPhase::Settled) {
        return;
    }
    let pid = std::process::id();
    let Some(session) = phases.session.clone() else {
        let _ = protocol::evolve::mark_phase(
            phase_path,
            protocol::evolve::HandoffPhase::Settled,
            pid,
            "successor server serving (no session named)",
        );
        return;
    };
    let text = format!(
        "evolve: handover settled; server pid {pid} is the successor and resumed this home"
    );
    let noticed =
        crate::commands::deliver_injected_with_render(d, &session, text, false, None).await;
    if let Err(why) = &noticed {
        tracing::warn!(session, error = %why, "could not notice the settled handoff to the session");
    }
    let _ = protocol::evolve::mark_phase(
        phase_path,
        protocol::evolve::HandoffPhase::Settled,
        pid,
        &format!("successor server serving; noticed={}", noticed.is_ok()),
    );
}

/// Gives back the evolution lease this handoff still holds once its successor
/// server serves.
///
/// # Invariant
///
/// Only a lease naming this handoff's stamp is removed: a lease another stage
/// took since is that stage's, never this one's.
fn release_lease(phase_path: &std::path::Path) {
    let (Some(dir), Some(stamp)) = (phase_path.parent(), phase_stamp(phase_path)) else {
        return;
    };
    release_lease_for(&Run::at(dir.to_path_buf()), &stamp);
}

/// Drops the lease only while it still names `stamp`.
pub(super) fn release_lease_for(run: &Run, stamp: &str) {
    if lease_holder(run).as_deref() == Some(stamp) {
        let _ = std::fs::remove_dir_all(run.lease());
    }
}

/// The stamp a phase file names: `evolve-<stamp>-phase.json`.
fn phase_stamp(phase_path: &std::path::Path) -> Option<String> {
    let name = phase_path.file_name()?.to_string_lossy().into_owned();
    let stamp = name.strip_prefix("evolve-")?.strip_suffix("-phase.json")?;
    (!stamp.is_empty()).then(|| stamp.to_string())
}

/// The `evolve` command: one verb, the handover's whole vocabulary.
pub(crate) async fn command(d: &Dispatch, args: &protocol::Args, origin: &Origin) -> Outcome {
    let verb = args.word("verb").unwrap_or("").trim();
    match verb {
        "stage" => stage::run(d, args, origin).await,
        "swap" => swap::run(d, args, origin).await,
        "status" => status::report(d, args, origin),
        "clean" => status::clean(d, args, origin),
        "" => Outcome::err("evolve needs a verb: stage, swap, status or clean"),
        other => Outcome::err(format!(
            "evolve does not know verb {other:?}; choose stage, swap, status or clean"
        )),
    }
}
