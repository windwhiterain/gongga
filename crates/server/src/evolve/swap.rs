//! `evolve swap`: prove the successor, then hand the home to it.
//!
//! # Invariant
//!
//! The order is the whole safety: snapshot the home and run the successor's
//! `--dry-run` on the copy, start the waiter outside this server's job and
//! prove it is beating, and only then cancel. A client/UI part is proved ready
//! by its `ok` receipt (a live pid and the staged protocol, written before any
//! server connection) before any server cancel; the handoff phase file records
//! `requested`, `ready`, `committed`, `served` and `settled` in order, and
//! `committed` is written immediately before the cancel. A refusal before
//! cancel leaves the old server running.
//!
//! # Invariant
//!
//! The waiter is spawned through `tools::detached::DetachedJob` with
//! `Arming::Never`: its own group and no job object armed, so no stop of this
//! server reaches it. The server itself sits in no channel job, so a detached
//! child outlives it. The bash skill needed a live relay channel to launder
//! the launcher out of the *agent's* job; a native swap has no such job to
//! escape.
//!
//! # Invariant
//!
//! The call is answered a receipt before the proof runs; the outcome is noticed
//! to the calling session. A handover's notice is written before the cancel with
//! `continue_turn = false`: the old server still writes the row and the
//! successor's resume reads it, so neither a notice racing the shutdown nor a
//! turn started only to be cut.

use std::path::Path;
use std::process::Stdio;

use crate::commands::{Dispatch, Origin, Outcome};

use super::stage::staged;
use super::{Manifest, Parts, Run, checkout_of, disk_line, now_secs, os, running_pid, snapshot};

/// How stale a heartbeat may be and still prove a waiter is in its loop.
const BEAT_FRESH_SECS: u64 = 10;

/// What one swap's work reached, so its caller knows which way it ends.
enum Done {
    /// The successor is waiting: notice the outcome, then cancel the old server.
    Cancel(String),
    /// No server is cancelled: the client/UI request is published and the lease
    /// is back.
    Requested(String),
}

/// Answers `evolve swap` at once; the proof and the handover run behind the answer.
///
/// # Invariant
///
/// Every refusal the arguments and the files on disk decide is the answer itself
/// -- the pointer, the lease, the staged binaries, the calling session -- so the
/// caller hears it at once. What needs the home and the successor (the snapshot,
/// the dry run, the waiter, the cancel) runs in the spawned task.
pub(super) async fn run(d: &Dispatch, args: &protocol::Args, origin: &Origin) -> Outcome {
    let stamp = args.word("stamp").unwrap_or("").trim().to_string();
    if stamp.is_empty() {
        return Outcome::err("evolve swap needs a stamp: evolve swap <stamp>");
    }
    let root = match checkout_of(args) {
        Ok(root) => root,
        Err(why) => return Outcome::err(format!("evolve swap: {why}")),
    };
    let run = Run::new(&root);
    let Some(manifest) = Manifest::read(&run.manifest(&stamp)) else {
        // A stage answers a receipt before it builds: a stamp with the lease and
        // no manifest is that build, not a missing stage.
        if super::lease_holder(&run).as_deref() == Some(stamp.as_str()) {
            return Outcome::err(format!(
                "evolve: stage {stamp} is still building in the background; wait for its notice \
                 before swapping it"
            ));
        }
        return Outcome::err(format!("evolve: no stage {stamp}; run evolve stage first"));
    };
    if let Some(current) = run.read_current() {
        if current != stamp {
            return Outcome::err(format!(
                "evolve: stage {stamp} is not the current evolution target (current: {current}); \
                 run evolve stage again if you meant the newest build"
            ));
        }
    }
    if let Some(holder) = super::lease_holder(&run) {
        if holder != stamp {
            return Outcome::err(format!(
                "evolve: stage {holder} holds the evolution lease, not {stamp}; run evolve status"
            ));
        }
    }
    let parts = match Parts::parse(manifest.get("parts").unwrap_or("")) {
        Ok(parts) => parts,
        Err(why) => return Outcome::err(why),
    };
    let exe = match staged(&manifest, "server") {
        Ok(path) => path,
        Err(why) => return Outcome::err(why),
    };
    let session = match super::calling_session(origin, "swap") {
        Ok(session) => session,
        Err(outcome) => return outcome,
    };

    let worker = d.clone();
    let work_origin = origin.clone();
    let asked = stamp.clone();
    let receipt_path = run.receipt_file(&stamp);
    let phase_path = run.phase_file(&stamp);
    tokio::spawn(async move {
        match work(
            &worker,
            &run,
            &root,
            &asked,
            &exe,
            parts,
            &manifest,
            &session,
            &receipt_path,
            &phase_path,
        )
        .await
        {
            Ok(Done::Cancel(text)) => {
                // Written before the cancel: the successor's resume is what reads it.
                super::notice(&worker, &session, text, false).await;
                let cancelled = crate::commands::cancel(&worker, &work_origin, true).await;
                tracing::info!(answer = %cancelled.message, "evolve swap cancelled the old server");
            }
            Ok(Done::Requested(text)) => super::notice(&worker, &session, text, true).await,
            Err(why) => {
                let _ = protocol::evolve::write_receipt(
                    &receipt_path,
                    false,
                    std::process::id(),
                    &format!("evolve swap {asked} failed: {why}"),
                );
                let _ = protocol::evolve::fail_phase(&phase_path, std::process::id(), &why);
                if !parts.server && super::lease_holder(&run).as_deref() == Some(asked.as_str()) {
                    let _ = std::fs::remove_dir_all(run.lease());
                }
                super::notice(
                    &worker,
                    &session,
                    format!("evolve swap {asked} failed: {why}"),
                    true,
                )
                .await;
            }
        }
    });

    let receipt = match parts.server {
        true => format!(
            "evolve swap {stamp} started in the background: it snapshots the home for the \
             successor's dry run, starts the successor outside this server and proves it is \
             waiting, then cancels -- this turn is cancelled and preserved, and the successor \
             resumes it. The outcome is noticed to this session.\n"
        ),
        false => format!(
            "evolve swap {stamp} started in the background: it asks the window to replace the \
             selected parts from the staged build. The outcome is noticed to this session.\n"
        ),
    };
    Outcome::ok(receipt)
}

/// The work behind the receipt: prove, publish, and come back with what is left
/// to do.
#[allow(clippy::too_many_arguments)]
async fn work(
    d: &Dispatch,
    run: &Run,
    root: &Path,
    stamp: &str,
    exe: &Path,
    parts: Parts,
    manifest: &Manifest,
    session: &str,
    receipt_path: &Path,
    phase_path: &Path,
) -> Result<Done, String> {
    let _ = std::fs::remove_file(receipt_path);
    let _ = std::fs::remove_file(phase_path);
    let home = d.agent.home.clone();
    let mut waiter_pid = 0u32;
    let staged_protocol = staged_protocol(exe).await?;
    if !parts.server && staged_protocol != protocol::PROTOCOL_VERSION {
        return Err(format!(
            "evolve: staged server speaks wire protocol {staged_protocol} and this server \
             speaks {}; a client/UI-only swap cannot cross wire protocols because the server \
             is not replaced. Swap with parts [\"server\",...] so server and client move \
             together",
            protocol::PROTOCOL_VERSION
        ));
    }
    if parts.server {
        if staged_protocol != protocol::PROTOCOL_VERSION && !parts.client {
            return Err(format!(
                "evolve: staged server speaks wire protocol {staged_protocol} and this server \
                 speaks {}; a server-only swap would strand the window's client. Stage and swap \
                 with parts [\"server\",\"client\"] or [\"server\",\"ui\"] so the client is \
                 replaced in the same handoff",
                protocol::PROTOCOL_VERSION
            ));
        }
        prove_on_snapshot(run, stamp, exe, &home, root).await?;
        // The waiter is proved before any request: a failed proof must not have
        // replaced a window.
        waiter_pid = start_waiter(run, stamp, exe, root, &home).await?;
    }

    if parts.client {
        let stated_owner = match manifest.pid("owner") {
            Some(pid) => pid,
            None => return Err(format!("evolve: stage {stamp} has no TUI owner")),
        };
        let mut owner = super::active_tui_owner(stated_owner).map_err(|why| {
            format!("evolve: TUI owner for stage {stamp} cannot run the handoff: {why}")
        })?;
        protocol::evolve::begin_phase(
            phase_path,
            Some(session),
            std::process::id(),
            &format!(
                "parts={} staged_protocol={staged_protocol}",
                manifest.get("parts").unwrap_or("")
            ),
        )
        .map_err(|e| format!("evolve: writing the handoff phase: {e}"))?;
        let mut request = protocol::Args::new();
        request.insert("owner", owner.to_string());
        request.insert("parts", manifest.get("parts").unwrap_or("").to_string());
        request.insert("client", manifest.get("client").unwrap_or("").to_string());
        request.insert("tui", manifest.get("tui").unwrap_or("").to_string());
        request.insert("receipt", receipt_path.to_string_lossy().into_owned());
        request.insert("phase", phase_path.to_string_lossy().into_owned());
        let answered = crate::commands::request_evolve(d, &request).await;
        if !answered.ok {
            return Err(format!(
                "evolve: the client/UI evolution request was refused; no server cancel was \
                 sent: {}",
                answered.message
            ));
        }
        // The wait has no total deadline: the receipt or the owner's exit ends it.
        let receipt = loop {
            if let Some(receipt) = protocol::evolve::read_receipt(receipt_path) {
                break receipt;
            }
            // Re-resolve the active leaf each round: a UI handoff leaves the old
            // TUI as console supervisor and its successor as the new leaf.
            match super::active_tui_owner(stated_owner) {
                Ok(leaf) => owner = leaf,
                Err(why) => {
                    if !os::alive(owner) {
                        return Err(format!(
                            "evolve: TUI owner pid {owner} exited before the {} handoff was \
                             confirmed ({why}); not cancelling the server",
                            manifest.get("parts").unwrap_or("")
                        ));
                    }
                }
            }
            if !os::alive(owner) {
                return Err(format!(
                    "evolve: TUI owner pid {owner} exited before the {} handoff was confirmed; \
                     not cancelling the server",
                    manifest.get("parts").unwrap_or("")
                ));
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        };
        if !receipt.ok {
            return Err(format!(
                "evolve: the {} handoff failed; no server cancel was sent: {}",
                manifest.get("parts").unwrap_or(""),
                receipt.message
            ));
        }
        if !os::alive(receipt.pid) {
            return Err(format!(
                "evolve: the handoff receipt named pid {}, which is not alive; not cancelling",
                receipt.pid
            ));
        }
        if !parts.server {
            // The successor is proved ready; only a server part still holds the lease.
            if super::lease_holder(run).as_deref() == Some(stamp) {
                let _ = std::fs::remove_dir_all(run.lease());
            }
            return Ok(Done::Requested(format!(
                "evolve: {} handoff confirmed for UI pid {owner}: {}",
                manifest.get("parts").unwrap_or(""),
                receipt.message
            )));
        }
    } else if protocol::evolve::read_phase(phase_path).is_none() {
        protocol::evolve::begin_phase(
            phase_path,
            Some(session),
            std::process::id(),
            &format!(
                "parts={} staged_protocol={staged_protocol}",
                manifest.get("parts").unwrap_or("")
            ),
        )
        .map_err(|e| format!("evolve: writing the handoff phase: {e}"))?;
    }

    // Last proof before cancel: alive and beating. Freshness is the question,
    // never elapsed time.
    if !os::alive(waiter_pid) {
        return Err(format!(
            "evolve: successor pid {waiter_pid} is gone; not cancelling"
        ));
    }
    let beat = std::fs::read_to_string(run.beat_file(stamp))
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
        .unwrap_or(0);
    if now_secs().saturating_sub(beat) > BEAT_FRESH_SECS {
        return Err(format!(
            "evolve: successor pid {waiter_pid} has no fresh heartbeat; not cancelling"
        ));
    }
    let Some(old_pid) = running_pid(&home) else {
        return Err(format!(
            "evolve: no live server on {}; refusing to cancel",
            home.display()
        ));
    };
    protocol::evolve::mark_phase(
        phase_path,
        protocol::evolve::HandoffPhase::Committed,
        std::process::id(),
        &format!("old_pid {old_pid}; waiter {waiter_pid}; staged_protocol {staged_protocol}"),
    )
    .map_err(|e| format!("evolve: recording the committed phase: {e}"))?;

    let mut report = format!("evolve swap {stamp} finished: the successor is proved and waiting\n");
    report.push_str(&disk_line("disk before:", root));
    report.push('\n');
    report.push_str(&format!(
        "old server pid {old_pid}; successor {} (pid {waiter_pid}) is waiting\n\
         cancelling now: this turn is cancelled and preserved, and the successor resumes it\n",
        exe.display()
    ));
    Ok(Done::Cancel(report))
}

/// The wire protocol the staged server binary speaks, asked of the binary itself.
async fn staged_protocol(exe: &Path) -> Result<u32, String> {
    let output = tokio::process::Command::new(exe)
        .arg("--protocol-version")
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| format!("evolve: running {} --protocol-version: {e}", exe.display()))?;
    if !output.status.success() {
        return Err(format!(
            "evolve: {} --protocol-version failed ({})",
            exe.display(),
            output.status
        ));
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u32>()
        .map_err(|e| {
            format!(
                "evolve: {} --protocol-version printed {:?}: {e}",
                exe.display(),
                String::from_utf8_lossy(&output.stdout).trim()
            )
        })
}

/// The successor's `--dry-run`, asked on a disposable SQLite-backup snapshot
/// before any cancel.
///
/// # Invariant
///
/// The copy runs on a thread the runtime does not own: `Runtime::drop` joins
/// blocking tasks, so a `spawn_blocking` copy running when this server stops
/// would hold the old process alive past its stop (measured 2026-12-25). The
/// thread dies with the process; the next swap removes its directory.
async fn prove_on_snapshot(
    run: &Run,
    stamp: &str,
    exe: &Path,
    home: &Path,
    root: &Path,
) -> Result<(), String> {
    let check = run.check_home(stamp);
    let _ = std::fs::remove_dir_all(&check);
    let (from, to) = (home.to_path_buf(), check.clone());
    let (copied, copied_rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("evolve-snapshot".to_string())
        .spawn(move || {
            let _ = copied.send(snapshot::copy(&from, &to));
        })
        .map_err(|e| format!("evolve: starting the snapshot copy: {e}"))?;
    let answered = copied_rx
        .await
        .map_err(|e| format!("evolve: the snapshot copy ended without an answer: {e}"))?;
    if let Err(e) = answered {
        let _ = std::fs::remove_dir_all(&check);
        return Err(format!(
            "evolve: could not copy {} for the successor dry run: {e}",
            home.display()
        ));
    }

    // Output to a file, never a pipe: a discovery script inheriting a pipe
    // can hold the wait open past the child's exit.
    let log = run.dry_log(stamp);
    let out =
        std::fs::File::create(&log).map_err(|e| format!("creating {}: {e}", log.display()))?;
    let err = out
        .try_clone()
        .map_err(|e| format!("cloning the dry-run log: {e}"))?;
    let status = tokio::process::Command::new(exe)
        .arg("--home")
        .arg(&check)
        .arg("--dry-run")
        .env("GONGGA_HOME", &check)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        // A server stopped mid-proof takes the child with it: an orphan dry run
        // on a disposable home is nobody's handover.
        .kill_on_drop(true)
        .status()
        .await
        .map_err(|e| format!("evolve: running the successor dry run: {e}"))?;
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&check);
    if !status.success() || !text.lines().any(|line| line.starts_with("dry run ok")) {
        return Err(format!(
            "evolve: the successor dry run failed on the copied home ({status}); not \
             cancelling -- the old server keeps the home and this turn keeps running\n{text}"
        ));
    }
    Ok(())
}

/// Starts the waiter outside every job of this server and waits for its pid
/// and heartbeat.
///
/// # Invariant
///
/// The proof has no total deadline: either the waiter beats (it is in its
/// loop) or the child exits (it failed to start, and the swap refuses). A
/// bound on the wait would turn a slow start into a failed handover.
async fn start_waiter(
    run: &Run,
    stamp: &str,
    exe: &Path,
    root: &Path,
    home: &Path,
) -> Result<u32, String> {
    let _ = std::fs::remove_file(run.pid_file(stamp));
    let _ = std::fs::remove_file(run.beat_file(stamp));
    // Detached: an own group, and on Windows not in any job of this server.
    let args = vec![
        "--evolve-wait".to_string(),
        run.manifest(stamp).display().to_string(),
    ];
    let mut job = crate::tools::detached::DetachedJob::launch_program_armed(
        exe,
        &args,
        root,
        &home.join("server.log"),
        &[],
        crate::tools::detached::Arming::Never,
    )
    .map_err(|e| format!("evolve: spawning the successor: {e}"))?;
    let child = job
        .take_child()
        .ok_or_else(|| "evolve: the successor was started without a child handle".to_string())?;
    prove_beating(run, stamp, child, home).await
}

/// Waits for the pid file and first beat; the child's own exit is the
/// refusal, not a hang.
async fn prove_beating(
    run: &Run,
    stamp: &str,
    mut child: tokio::process::Child,
    home: &Path,
) -> Result<u32, String> {
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!(
                "evolve: the successor exited ({status}) before it began waiting; see {}",
                home.join("server.log").display()
            ));
        }
        let pid = std::fs::read_to_string(run.pid_file(stamp))
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let beat = std::fs::read_to_string(run.beat_file(stamp))
            .ok()
            .map(|text| !text.trim().is_empty())
            .unwrap_or(false);
        if pid != 0 && beat {
            // The claim `swap` reads: this successor was started by the server
            // itself, detached, in no job a cancel can reach.
            let _ = std::fs::write(
                run.outside_file(stamp),
                "server detached spawn: no job of this server holds it\n",
            );
            return Ok(pid);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}
