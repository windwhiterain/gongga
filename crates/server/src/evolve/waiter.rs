//! The waiting successor: `gongga-server --evolve-wait <manifest>`. See
//! `docs/notes/server-evolve.md`.
//!
//! # Invariant
//!
//! The wait has no total deadline. A bound port may be a healthy draining
//! shutdown, so elapsed time alone is never a kill condition and never a
//! failure: the successor is detached, and waiting costs nobody anything.
//!
//! # Invariant
//!
//! Exactly one hung shape is escalated: the old pid alive while its port is
//! already free, held for one grace. Before any kill the image must read as
//! `gongga-server[.exe]`, a same-image supervisor is ended first (it would
//! restart the worker), and every kill is pid-only -- never a tree, which
//! would take the detached relays the handover inherits.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::{Manifest, Run, now_secs, os};

/// The grace a port-free/pid-alive shape must hold. The env seam is the
/// self-test's; a real handover leaves the default.
const HUNG_GRACE_DEFAULT: u64 = 60;

/// Runs the waiter to its end: the home taken, the queue left, or a refusal.
pub fn run(manifest_path: &Path) -> anyhow::Result<()> {
    let manifest = Manifest::read(manifest_path)
        .ok_or_else(|| anyhow::anyhow!("no manifest at {}", manifest_path.display()))?;
    let dir = manifest_path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("manifest has no directory"))?;
    let run = Run::at(dir.to_path_buf());
    let stamp = manifest.get("stamp").unwrap_or("").to_string();
    let exe = PathBuf::from(manifest.get("server").unwrap_or(""));
    let old_pid = manifest.pid("old_pid").unwrap_or(0);
    let old_bind: SocketAddr = manifest
        .get("old_bind")
        .unwrap_or("127.0.0.1:9700")
        .parse()
        .map_err(|e| anyhow::anyhow!("manifest old_bind is not an address: {e}"))?;
    let old_home = PathBuf::from(manifest.get("old_home").unwrap_or(""));
    let old_dir = PathBuf::from(manifest.get("old_dir").unwrap_or(""));
    let clean = manifest.get("clean") == Some("1");
    let mut args: Vec<String> = std::fs::read_to_string(manifest.get("old_args").unwrap_or(""))
        .map(|text| text.lines().map(str::to_string).collect())
        .unwrap_or_default();
    // Invariant: `--parent` stays the console supervisor, but `--parent-protocol` must be ours.
    if let Some(at) = args.iter().position(|arg| arg == "--parent-protocol")
        && let Some(value) = args.get_mut(at + 1)
    {
        *value = protocol::PROTOCOL_VERSION.to_string();
    }
    let parent = super::stage::flag_value(&args, "--parent");

    // The pid file holds the OS's own pid: every check downstream is a
    // handle query.
    std::fs::write(run.pid_file(&stamp), format!("{}\n", std::process::id()))?;
    if run.lease().is_dir() {
        let _ = std::fs::write(run.lease().join("pid"), format!("{}\n", std::process::id()));
    }
    beat(&run, &stamp);

    // A server with a dead --parent stops itself at once: taking the home
    // would hand it to a server that cannot live.
    if let Ok(parent_pid) = parent.parse::<u32>() {
        if parent_pid != 0 && !os::alive(parent_pid) {
            withdraw(
                &run,
                &stamp,
                &format!(
                    "the window that owned the old server (pid {parent_pid}) is gone; \
                     not taking the home"
                ),
            );
            return Ok(());
        }
    }

    let grace: u64 = std::env::var("GONGGA_EVOLVE_HUNG_GRACE")
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or(HUNG_GRACE_DEFAULT);
    let mut port_free_since = 0u64;
    let mut last_escalation = 0u64;
    let mut tick = 0u64;
    loop {
        // Only the newest stage takes the home; an abandoned waiter leaves.
        // No pointer means nothing supersedes this one.
        if let Some(current) = run.read_current() {
            if current != stamp {
                println!("evolve: stage {stamp} was superseded by {current}; leaving the queue");
                return Ok(());
            }
        }
        let alive = old_pid != 0 && os::alive(old_pid);
        let bound = os::port_bound(old_bind);
        let now = now_secs();
        // Escalate only the exact hung shape; any other combination resets
        // the grace.
        if alive && !bound {
            if port_free_since == 0 {
                port_free_since = now;
            } else if now - port_free_since >= grace && now - last_escalation >= grace {
                println!(
                    "evolve: old pid {old_pid} released port {} but stayed alive for {grace}s; \
                     the stop path is hung; force-ending it",
                    old_bind.port()
                );
                force_end_hung_server(old_pid);
                // A fresh grace before any retry, so a denied kill is not
                // retried every tick.
                last_escalation = now;
                port_free_since = now;
            }
        } else {
            port_free_since = 0;
        }
        if !alive && !bound {
            return take_home(
                &run,
                &stamp,
                &exe,
                &old_home,
                &old_dir,
                old_bind,
                &args,
                clean,
                manifest.get("parts").unwrap_or(""),
            );
        }
        beat(&run, &stamp);
        if tick % 60 == 0 {
            println!(
                "evolve: waiting for the home (old pid {old_pid} alive={alive}, \
                 port {} still bound={bound})",
                old_bind.port()
            );
        }
        tick += 1;
        // Fast while a handover is expected, slow once it is not.
        std::thread::sleep(if tick <= 25 {
            Duration::from_millis(200)
        } else {
            Duration::from_secs(1)
        });
    }
}

fn beat(run: &Run, stamp: &str) {
    let _ = std::fs::write(run.beat_file(stamp), format!("{}\n", now_secs()));
}

/// The `--parent` pid carried by the server's old argv, or zero when none.
fn parent_pid(args: &[String]) -> u32 {
    super::stage::flag_value(args, "--parent")
        .trim()
        .parse::<u32>()
        .unwrap_or(0)
}

/// Leaves the queue without taking the home: the handoff never committed.
///
/// # Invariant
///
/// Only this waiter's own files and a lease naming this stamp are removed; the
/// pointer is cleared only while it names this stamp, and the phase records
/// the refusal beside whatever steps were reached.
fn withdraw(run: &Run, stamp: &str, why: &str) {
    println!("evolve: {why}; withdrawing without taking the home");
    let _ = protocol::evolve::fail_phase(&run.phase_file(stamp), std::process::id(), why);
    let lease = run.lease();
    let holder = std::fs::read_to_string(lease.join("stamp"))
        .ok()
        .map(|text| text.trim().to_string());
    if holder.as_deref() == Some(stamp) {
        let _ = std::fs::remove_dir_all(&lease);
    }
    let _ = std::fs::remove_file(run.pid_file(stamp));
    let _ = std::fs::remove_file(run.beat_file(stamp));
    if run.read_current().as_deref() == Some(stamp) {
        let _ = std::fs::remove_file(run.current());
    }
}

/// Force-end a hung old server in the order its supervised tree needs.
///
/// # Invariant
///
/// Never a tree kill here: the detached relays a `cancel` with `keep_alive`
/// left alive are what this handover inherits. The supervisor is ended first
/// because it restarts a worker that dies on a signal; the image guard refuses
/// a recycled pid that is no longer the server.
fn force_end_hung_server(old_pid: u32) {
    match os::image(old_pid).as_deref() {
        Some("gongga-server" | "gongga-server.exe") => {}
        other => {
            println!(
                "evolve: refusing to force-end pid {old_pid}: image '{}' is not gongga-server",
                other.unwrap_or("gone")
            );
            return;
        }
    }
    if let Some(parent) = crate::process::parent_of(old_pid) {
        if parent != old_pid {
            match os::image(parent).as_deref() {
                Some("gongga-server" | "gongga-server.exe") => {
                    if os::terminate(parent) {
                        println!(
                            "evolve: force-ended hung supervisor pid {parent} \
                             (parent of worker {old_pid})"
                        );
                    } else {
                        println!(
                            "evolve: could not force-end supervisor pid {parent}; \
                             ending the worker anyway"
                        );
                    }
                }
                other => {
                    // An old launcher or another parent: it exits on its own
                    // once the worker is gone, and it is not this verb's to kill.
                    println!(
                        "evolve: parent pid {parent} is '{}', not a gongga-server \
                         supervisor; leaving it",
                        other.unwrap_or("gone")
                    );
                }
            }
        }
    }
    if os::terminate(old_pid) {
        println!(
            "evolve: force-ended hung old server pid {old_pid}; the successor takes the home now"
        );
    } else {
        println!("evolve: could not force-end hung old server pid {old_pid}");
    }
}

/// The home is free: clean if armed, land in the old directory, drop the
/// traces, start the old argv.
fn take_home(
    run: &Run,
    stamp: &str,
    exe: &Path,
    old_home: &Path,
    old_dir: &Path,
    old_bind: SocketAddr,
    args: &[String],
    clean: bool,
    parts: &str,
) -> anyhow::Result<()> {
    // Invariant: the handoff is taken only while the owning window is alive and
    // the swap committed. A phase-aware swap records `committed`; a pre-phase
    // swap is bridged by its ok receipt when it had a client/UI part, and by the
    // live parent alone when it was server-only (no receipt exists for those).
    // Anything else withdraws, never starts a server under a dead window or an
    // uncommitted request.
    let parent = parent_pid(args);
    if parent != 0 && !os::alive(parent) {
        withdraw(
            run,
            stamp,
            &format!(
                "the window that owned the old server (pid {parent}) is gone before take-home"
            ),
        );
        return Ok(());
    }
    let phase_path = run.phase_file(stamp);
    let committed = match protocol::evolve::read_phase(&phase_path) {
        Some(phases) => phases.reached(protocol::evolve::HandoffPhase::Committed),
        None => {
            let client_part = parts
                .split(',')
                .any(|part| matches!(part.trim(), "client" | "ui"));
            if client_part {
                let receipt = protocol::evolve::read_receipt(&run.receipt_file(stamp));
                match receipt {
                    Some(receipt) if receipt.ok && os::alive(receipt.pid) => {
                        let _ = protocol::evolve::begin_phase(
                            &phase_path,
                            None,
                            std::process::id(),
                            "handoff begun before phase files",
                        );
                        let _ = protocol::evolve::mark_phase(
                            &phase_path,
                            protocol::evolve::HandoffPhase::Ready,
                            receipt.pid,
                            &format!("pre-phase successor ready: {}", receipt.message),
                        );
                        let _ = protocol::evolve::mark_phase(
                            &phase_path,
                            protocol::evolve::HandoffPhase::Committed,
                            std::process::id(),
                            "pre-phase swap committed by observation",
                        );
                        true
                    }
                    _ => false,
                }
            } else {
                // A pre-phase server-only handoff wrote no receipt; the swap's own
                // cancel is its commit, and the live parent checked above is its
                // proof. A directly driven waiter (no parts) reads the same.
                let _ = protocol::evolve::begin_phase(
                    &phase_path,
                    None,
                    std::process::id(),
                    "pre-phase server-only handoff",
                );
                let _ = protocol::evolve::mark_phase(
                    &phase_path,
                    protocol::evolve::HandoffPhase::Committed,
                    std::process::id(),
                    "pre-phase server-only swap committed by observation",
                );
                true
            }
        }
    };
    if !committed {
        withdraw(run, stamp, "the handoff was not committed");
        return Ok(());
    }
    let root = run.dir().parent().map(Path::to_path_buf);
    if clean {
        if let Some(root) = &root {
            println!("evolve: mbx clean before taking the home");
            match which::which("mbx") {
                Ok(mbx) => {
                    let _ = Command::new(mbx)
                        .arg("clean")
                        .current_dir(root)
                        .env_remove("CARGO_TARGET_DIR")
                        .stdin(Stdio::null())
                        .status();
                }
                Err(e) => println!("evolve: mbx not found ({e}); carrying on"),
            }
        }
    }
    // The successor lands in the old server's directory, not the home: a new
    // session with no --cwd opens there.
    let land = if std::env::set_current_dir(old_dir).is_ok() {
        old_dir.to_path_buf()
    } else {
        println!(
            "evolve: the old server's directory {} is gone; taking the home from {}",
            old_dir.display(),
            old_home.display()
        );
        std::env::set_current_dir(old_home)
            .map_err(|e| anyhow::anyhow!("no home at {}: {e}", old_home.display()))?;
        old_home.to_path_buf()
    };
    println!(
        "evolve: taking the home as {} on {old_bind} ({} argument(s) carried over, from {})",
        old_home.display(),
        args.len(),
        land.display()
    );
    // A claim left behind blocks the next handover; a pid file left behind
    // reads as a waiter, and `clean` kills waiters.
    let _ = std::fs::remove_dir_all(run.lease());
    let _ = std::fs::remove_file(run.pid_file(stamp));
    let _ = std::fs::remove_file(run.beat_file(stamp));
    let _ = std::fs::write(run.served_file(stamp), format!("{}\n", now_secs()));
    let _ = protocol::evolve::mark_phase(
        &run.phase_file(stamp),
        protocol::evolve::HandoffPhase::Served,
        std::process::id(),
        "home taken; successor spawned",
    );

    let mut command = Command::new(exe);
    command
        .args(args)
        .current_dir(&land)
        .env("GONGGA_EVOLVE_PHASE", run.phase_file(stamp))
        .stdin(Stdio::null())
        // The supervisor's words about this process are not the successor's:
        // it must start its own watchdog.
        .env_remove(crate::supervise::SUPERVISED)
        .env_remove(crate::supervise::SUPERVISOR)
        .env_remove(crate::supervise::LAST_EXIT);
    // The successor keeps the home's one log (`docs/notes/server-supervise.md`).
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(old_home.join("server.log"))?;
    command.stdout(log.try_clone()?).stderr(log);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // This process is the server from here on, pid and all.
        let error = command.exec();
        anyhow::bail!("exec of {} failed: {error}", exe.display());
    }
    #[cfg(windows)]
    {
        // Windows exec keeps no pid: spawn and leave. Its lifetime is the
        // --parent it carries; it starts its own supervisor.
        let child = command
            .spawn()
            .map_err(|e| anyhow::anyhow!("spawning {} failed: {e}", exe.display()))?;
        println!(
            "evolve: successor started as pid {}; this waiter leaves",
            child.id()
        );
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        anyhow::bail!("taking the home is unsupported on this platform")
    }
}
