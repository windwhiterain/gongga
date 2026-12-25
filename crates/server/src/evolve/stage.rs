//! `evolve stage`: build, copy aside, write the manifest and the pointer.
//! Nothing is restarted.
//!
//! # Invariant
//!
//! The old server's facts come from this process itself -- its argv, pid, home
//! and bind -- never from a process-table query: the command runs inside the
//! very server a handover replaces, so there is nothing to guess.
//!
//! # Invariant
//!
//! The call is answered a receipt before the build runs and the outcome is
//! noticed to the calling session; a build is minutes of another program's work
//! and no command answer waits on it. The lease is taken before the receipt, so
//! a second stage is refused by the answer itself.

use std::path::{Path, PathBuf};

use crate::commands::{Dispatch, Origin, Outcome, flag_of};

use super::{Manifest, Parts, Run, checkout_of, disk_line, os, running_pid, stamp, take_lease};

/// The programs a stage copies aside: the server and everything a client/UI
/// handover may need beside it.
const PROGRAMS: [&str; 4] = [
    "gongga-server",
    "gongga-client",
    "gongga-tui",
    "gongga-relay",
];

/// Answers `evolve stage` at once; the build and the copy run behind the answer.
///
/// # Invariant
///
/// What the arguments decide is the answer itself -- the lease, the parts, the
/// owner pid -- and the receipt names the stamp so the caller can say which build
/// it is waiting for. Everything else (the build, the migration-chain check, the
/// copies, the manifest and the pointer) runs in the spawned task and ends as a
/// notice to the calling session.
pub(super) async fn run(d: &Dispatch, args: &protocol::Args, origin: &Origin) -> Outcome {
    let Some(root) = checkout_of(d, origin) else {
        return Outcome::err("evolve stage: no Cargo.toml above the session's directory");
    };
    let run = Run::new(&root);
    let parts = match Parts::of_args(args) {
        Ok(parts) => parts,
        Err(why) => return Outcome::err(why),
    };
    let clean = match flag_of(args, "clean") {
        Ok(value) => value.unwrap_or(false),
        Err(why) => return Outcome::err(why),
    };
    let owner_arg = match args.word("owner") {
        Some(word) => match word.trim().parse::<u32>() {
            Ok(pid) if pid != 0 => Some(pid),
            _ => return Outcome::err("evolve --owner must be a non-zero TUI pid"),
        },
        None => None,
    };
    let session = match super::calling_session(origin, "stage") {
        Ok(session) => session,
        Err(outcome) => return outcome,
    };

    let stamp = stamp();
    if let Err(why) = take_lease(&run, &stamp) {
        return Outcome::err(why);
    }
    let worker = d.clone();
    let asked = stamp.clone();
    tokio::spawn(async move {
        let text =
            match build_and_manifest(&worker, &run, &root, &asked, parts, clean, owner_arg).await {
                Ok(report) => format!("evolve stage {asked} finished.\n{report}"),
                Err(why) => {
                    // A stage that did not finish is not a handover in flight.
                    release_if_ours(&run, &asked);
                    format!("evolve stage {asked} failed: {why}")
                }
            };
        super::notice(&worker, &session, text, true).await;
    });
    Outcome::ok(format!(
        "evolve stage {stamp} started in the background (parts: {}): it builds, copies the \
         binaries aside and writes the manifest, then notices this session with the outcome\n\
         next: evolve swap {stamp} -- once that notice arrives: it proves the successor on a \
         snapshot of the home, starts it outside this server, then cancels\n",
        parts.stated()
    ))
}

/// Drops the lease only while it still names this stage.
fn release_if_ours(run: &Run, stamp: &str) {
    if super::lease_holder(run).as_deref() == Some(stamp) {
        let _ = std::fs::remove_dir_all(run.lease());
    }
}

async fn build_and_manifest(
    d: &Dispatch,
    run: &Run,
    root: &Path,
    stamp: &str,
    parts: Parts,
    clean: bool,
    owner_arg: Option<u32>,
) -> Result<String, String> {
    let mut report = String::new();
    report.push_str(&disk_line("disk:", root));
    report.push('\n');

    report.push_str("== build ==\n");
    let mbx = which::which("mbx").map_err(|e| format!("mbx not found on PATH: {e}"))?;
    let built = capture(&mbx, &["build"], root)
        .await
        .map_err(|e| format!("running mbx build: {e}"))?;
    report.push_str(&tail(&String::from_utf8_lossy(&built.stdout), 1200));
    report.push_str(&tail(&String::from_utf8_lossy(&built.stderr), 1200));
    if !built.status.success() {
        return Err(format!(
            "evolve: building the harness failed ({}); nothing was staged\n{report}",
            built.status
        ));
    }

    // A dirty tree may raise VERSION with no commit hook: judge the chain
    // while the old server still owns the home.
    let bash = which::which("bash").map_err(|e| format!("bash not found on PATH: {e}"))?;
    let script = root.join("scripts/migrate_chain_check.sh");
    let chain = capture(
        &bash,
        &[
            script.to_string_lossy().as_ref(),
            "--root",
            &root.to_string_lossy(),
        ],
        root,
    )
    .await
    .map_err(|e| format!("running migrate_chain_check: {e}"))?;
    if !chain.status.success() {
        return Err(format!(
            "evolve: the build raises VERSION past a migrator not committed on ship HEAD; \
             publish it first (scripts/ship.sh -m ...)\n{}{}",
            String::from_utf8_lossy(&chain.stdout),
            String::from_utf8_lossy(&chain.stderr)
        ));
    }

    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let stage = run.stage_dir(stamp);
    std::fs::create_dir_all(&stage).map_err(|e| format!("creating {}: {e}", stage.display()))?;
    for program in PROGRAMS {
        let source = root.join(format!("target/debug/{program}{suffix}"));
        if !source.is_file() {
            return Err(format!("evolve: no built {}", source.display()));
        }
        std::fs::copy(&source, stage.join(format!("{program}{suffix}")))
            .map_err(|e| format!("copying {program}: {e}"))?;
    }

    let build = build_id(root);

    // This process is the old server: its own words are the successor's argv.
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let old_pid = std::process::id();
    let home = d.agent.home.clone();
    let old_bind = d.agent.config.anchor().bind.to_string();
    let old_owner = flag_value(&argv, "--parent");
    let old_dir = std::fs::read_to_string(home.join("server.cwd"))
        .ok()
        .and_then(|text| text.lines().next().map(str::to_string))
        .filter(|dir| !dir.trim().is_empty())
        .unwrap_or_else(|| root.to_string_lossy().into_owned());
    if running_pid(&home) != Some(old_pid) {
        return Err(format!(
            "evolve: {}'s server.lock does not name this process ({old_pid}); \
             refusing to stage a handover for a home this server does not hold",
            home.display()
        ));
    }

    let owner = owner_arg.or_else(|| old_owner.parse::<u32>().ok());
    if parts.client {
        let Some(owner) = owner else {
            return Err(
                "evolve: client/UI evolution needs --owner <tui-pid>; this server names no --parent"
                    .into(),
            );
        };
        if !os::alive(owner) {
            return Err(format!("evolve: TUI owner pid {owner} is not alive"));
        }
        match os::image(owner).as_deref() {
            Some("gongga-tui" | "gongga-tui.exe") => {}
            other => {
                return Err(format!(
                    "evolve: owner pid {owner} is {}, not gongga-tui",
                    other.unwrap_or("unknown")
                ));
            }
        }
        if !old_owner.is_empty() && old_owner != owner.to_string() {
            return Err(format!(
                "evolve: server belongs to window {old_owner}, not requested window {owner}"
            ));
        }
    }

    let args_file = run.args_file(stamp);
    std::fs::write(
        &args_file,
        argv.iter()
            .map(|arg| format!("{arg}\n"))
            .collect::<String>(),
    )
    .map_err(|e| format!("writing the old argv: {e}"))?;

    let mut manifest = Manifest::default();
    manifest.set("stamp", stamp);
    manifest.set("stage", stage.to_string_lossy());
    manifest.set("parts", parts.stated());
    manifest.set("build", &build);
    manifest.set(
        "owner",
        owner
            .map(|pid| pid.to_string())
            .unwrap_or_else(|| "none".into()),
    );
    for program in PROGRAMS {
        let key = program.strip_prefix("gongga-").unwrap_or(program);
        manifest.set(
            key,
            stage.join(format!("{program}{suffix}")).to_string_lossy(),
        );
    }
    manifest.set("old_pid", old_pid.to_string());
    manifest.set("old_home", home.to_string_lossy());
    manifest.set("old_bind", &old_bind);
    manifest.set(
        "old_owner",
        if old_owner.is_empty() {
            "none"
        } else {
            &old_owner
        },
    );
    manifest.set("old_dir", &old_dir);
    manifest.set("old_args", args_file.to_string_lossy());
    manifest.set("clean", if clean { "1" } else { "0" });
    manifest
        .write(&run.manifest(stamp))
        .map_err(|e| format!("writing the manifest: {e}"))?;
    std::fs::write(run.current(), format!("{stamp}\n"))
        .map_err(|e| format!("writing evolve-current: {e}"))?;

    report.push_str(&manifest.text());
    report.push_str(&format!(
        "\nnext: evolve swap {stamp} -- it proves the successor on a snapshot, \
         starts it outside this server, then cancels\n"
    ));
    if clean && parts.server {
        report.push_str(
            "armed: the successor runs 'mbx clean' after the old server is gone, before it binds\n",
        );
    }
    report.push_str(
        "an earlier attempt still waiting will leave on its own; 'evolve clean' says who is left\n",
    );
    Ok(report)
}

/// One program's captured run, output and all.
async fn capture(
    program: &Path,
    args: &[&str],
    cwd: &Path,
) -> std::io::Result<std::process::Output> {
    tokio::process::Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .output()
        .await
}

/// The last `chars` characters of a build's output: the verdict lives at the end.
fn tail(text: &str, chars: usize) -> String {
    let trimmed = text.trim_end();
    match trimmed.char_indices().rev().nth(chars) {
        Some((start, _)) => format!("…{}\n", &trimmed[start..]),
        None => format!("{trimmed}\n"),
    }
}

/// The build a stage carries: `GONGGA_BUILD` when stated, else the checkout's
/// sha with a dirty marker.
fn build_id(root: &Path) -> String {
    if let Ok(build) = std::env::var("GONGGA_BUILD") {
        if !build.trim().is_empty() {
            return build;
        }
    }
    let sha = std::process::Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .current_dir(root)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_default();
    if sha.is_empty() {
        return "unknown".into();
    }
    let dirty = std::process::Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(root)
        .output()
        .ok()
        .map(|out| !out.stdout.is_empty())
        .unwrap_or(false);
    if dirty { format!("{sha}-dirty") } else { sha }
}

/// The value after a flag in an argv, empty when it was not named.
pub(super) fn flag_value(argv: &[String], want: &str) -> String {
    argv.iter()
        .position(|arg| arg == want)
        .and_then(|at| argv.get(at + 1))
        .cloned()
        .unwrap_or_default()
}

/// The staged binary paths a manifest names, for a part that must exist.
pub(super) fn staged(manifest: &Manifest, key: &str) -> Result<PathBuf, String> {
    let path = manifest
        .get(key)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| format!("evolve: the manifest names no {key} binary"))?;
    let path = PathBuf::from(path);
    if !path.is_file() {
        return Err(format!("evolve: no staged {key} at {}", path.display()));
    }
    Ok(path)
}
