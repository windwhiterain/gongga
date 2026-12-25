//! `evolve status` and `evolve clean`: what is staged, who waits, and the end
//! of successors nobody is going to swap.
//!
//! # Invariant
//!
//! Neither verb may choose the server or the process it hangs from: a kill
//! aimed at either takes the server down. The stamp only says who may take the
//! home *next*, so a later `stage` moves it away from the waiter a server is
//! actually hanging from -- the pid guard, not the stamp, is what keeps it.

use crate::commands::{Dispatch, Origin, Outcome, flag_of};

use super::{
    Manifest, Run, checkout_of, disk_line, lease_holder, lease_live, os, running_pid,
    same_as_server,
};

pub(super) fn report(d: &Dispatch, _args: &protocol::Args, origin: &Origin) -> Outcome {
    let Some(root) = checkout_of(d, origin) else {
        return Outcome::err("evolve status: no Cargo.toml above the session's directory");
    };
    let run = Run::new(&root);
    let home = d.agent.home.clone();
    let mut text = String::new();
    text.push_str(&disk_line("disk:", &root));
    text.push('\n');
    let current = run.read_current().unwrap_or_else(|| "none".into());
    text.push_str(&format!("current: {current}\n"));
    let manifest = Manifest::read(&run.manifest(&current));
    if let Some(manifest) = &manifest {
        for key in ["parts", "build", "owner", "stage"] {
            text.push_str(&format!("{key}: {}\n", manifest.get(key).unwrap_or("")));
        }
        if manifest.get("clean") == Some("1") {
            text.push_str("armed: the current successor runs 'mbx clean' before it binds\n");
        }
    }
    if let Some(holder) = lease_holder(&run) {
        let state = if !lease_live(&run) {
            "holder gone; the next stage takes it over"
        } else if run.pid_file(&holder).exists() {
            "is waiting to take the home"
        } else if !run.manifest(&holder).is_file() {
            // A stage answers before it builds: the lease without a manifest is
            // that build still running behind its receipt.
            "is building; no manifest yet"
        } else if manifest
            .as_ref()
            .and_then(|m| m.get("parts"))
            .is_some_and(|parts| parts.contains("server"))
        {
            "is staged; swap starts its server successor"
        } else {
            "is staged; swap applies its client/UI request"
        };
        text.push_str(&format!("lease: stage {holder} {state}\n"));
    }
    let server_pid = running_pid(&home).unwrap_or(0);
    let lock = std::fs::read_to_string(home.join("server.lock"))
        .ok()
        .map(|text| text.trim().to_string())
        .unwrap_or_else(|| "none".into());
    text.push_str(&format!("server.lock: {lock}\n"));
    let bind = d.agent.config.anchor().bind;
    text.push_str(&format!(
        "port {}: {}\n",
        bind.port(),
        if os::port_bound(bind) {
            "bound"
        } else {
            "not bound"
        }
    ));
    text.push_str("staged:\n");
    let mut manifests: Vec<_> = std::fs::read_dir(run.dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.starts_with("evolve-") && name.ends_with(".txt")
        })
        .collect();
    manifests.sort_by_key(|entry| {
        entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
    });
    for entry in manifests.iter().rev().take(3) {
        text.push_str(&format!("  {}\n", entry.path().display()));
    }
    text.push_str("successors:\n");
    for (stamp, pid) in waiters(&run) {
        if !os::alive(pid) {
            continue;
        }
        if same_as_server(pid, server_pid) {
            text.push_str(&format!(
                "  {stamp}: pid {pid} is the server or the process it hangs from\n"
            ));
            continue;
        }
        let mark = if stamp == current {
            " (current)"
        } else {
            " (superseded; 'evolve clean' ends it)"
        };
        text.push_str(&format!("  {stamp}: pid {pid} waiting{mark}\n"));
    }
    Outcome::ok(text)
}

pub(super) fn clean(d: &Dispatch, args: &protocol::Args, origin: &Origin) -> Outcome {
    let artifacts = match flag_of(args, "artifacts") {
        Ok(value) => value.unwrap_or(false),
        Err(why) => return Outcome::err(why),
    };
    let Some(root) = checkout_of(d, origin) else {
        return Outcome::err("evolve clean: no Cargo.toml above the session's directory");
    };
    let run = Run::new(&root);
    let home = d.agent.home.clone();
    let current = run.read_current().unwrap_or_default();
    let server_pid = running_pid(&home).unwrap_or(0);
    // The stage whose waiter became the server (unix exec keeps the pid):
    // its artifacts are a live process's image and stay.
    let live_stamp = waiters(&run)
        .into_iter()
        .find(|(_, pid)| *pid == server_pid && server_pid != 0)
        .map(|(stamp, _)| stamp)
        .unwrap_or_default();

    let mut text = String::new();
    let (mut killed, mut left, mut kept) = (0, 0, 0);
    for (stamp, pid) in waiters(&run) {
        if !os::alive(pid) {
            continue;
        }
        if same_as_server(pid, server_pid) {
            text.push_str(&format!(
                "  keep    {stamp} (pid {pid} is the server or the process it hangs from)\n"
            ));
            kept += 1;
            continue;
        }
        if stamp == current {
            text.push_str(&format!("  keep    {stamp} (pid {pid}, current)\n"));
            kept += 1;
            continue;
        }
        // Pid alone, never a tree: the relays a cancel kept alive must
        // survive every kill here.
        if os::terminate(pid) {
            text.push_str(&format!("  killed  {stamp} (pid {pid}, superseded)\n"));
            killed += 1;
        } else {
            text.push_str(&format!(
                "  left    {stamp} (pid {pid}); could not kill it\n"
            ));
            left += 1;
        }
    }
    text.push_str(&format!(
        "waiters: {killed} killed, {left} left running, {kept} kept\n"
    ));

    if let Some(holder) = lease_holder(&run) {
        let holder_pid = std::fs::read_to_string(run.lease().join("pid"))
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let waiter_pid = std::fs::read_to_string(run.pid_file(&holder))
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
            .unwrap_or(0);
        // Not `lease_live`: a stage that is only staged is exactly what clean is for.
        if os::alive(holder_pid) || os::alive(waiter_pid) {
            text.push_str(&format!(
                "  lease   stage {holder} (pid {holder_pid}) is still evolving; kept\n"
            ));
        } else {
            let _ = std::fs::remove_dir_all(run.lease());
            text.push_str(&format!(
                "  lease   stage {holder} was abandoned; released\n"
            ));
        }
    }

    if !artifacts {
        text.push_str(
            "(pass --artifacts to delete the staged files of every stamp but the current one)\n",
        );
        return Outcome::ok(text);
    }
    if current.is_empty() {
        text.push_str(
            "no evolve-current, so nothing says which stamp is live; not deleting anything\n",
        );
        return Outcome::ok(text);
    }
    let (mut removed, mut removed_dirs) = (0, 0);
    let entries: Vec<_> = std::fs::read_dir(run.dir())
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stamp) = artifact_stamp(&name) else {
            continue;
        };
        if stamp == current || (!live_stamp.is_empty() && stamp == live_stamp) {
            continue;
        }
        let path = entry.path();
        let result = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        match result {
            Ok(()) => {
                if path.is_dir() {
                    removed_dirs += 1;
                } else {
                    removed += 1;
                }
            }
            Err(_) => text.push_str(&format!(
                "  left    {} (a staged file is still held)\n",
                path.display()
            )),
        }
    }
    text.push_str(&format!(
        "artifacts: {removed} file(s) removed; {removed_dirs} stage directory/directories removed\n"
    ));
    Outcome::ok(text)
}

/// Every waiter pid file on disk: `(stamp, pid)`, whether alive or not.
fn waiters(run: &Run) -> Vec<(String, u32)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(run.dir()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix("evolve-") else {
            continue;
        };
        let Some(stamp) = rest.strip_suffix("-launch.pid") else {
            continue;
        };
        let pid = std::fs::read_to_string(entry.path())
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
            .unwrap_or(0);
        if pid != 0 {
            found.push((stamp.to_string(), pid));
        }
    }
    found
}

/// The stamp an artifact name belongs to; `None` for the pointer, the lease,
/// and non-stage shapes.
fn artifact_stamp(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("evolve-")?;
    if rest.len() < 15 {
        return None;
    }
    let stamp = &rest[..15];
    let bytes = stamp.as_bytes();
    if bytes[8] != b'-'
        || !bytes[..8].iter().all(u8::is_ascii_digit)
        || !bytes[9..15].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    Some(stamp)
}
