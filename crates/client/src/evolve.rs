//! Selective client/UI evolution.
//!
//! See `docs/notes/client-ui-evolve.md`.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, bail};
use serde::Deserialize;

use home_lock::HomeLock;

use crate::Args;

/// The selected parts of one evolution request.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Parts {
    pub server: bool,
    pub client: bool,
    pub ui: bool,
}

/// One `evolve` event-log payload.
#[derive(Debug, Clone, Deserialize)]
pub struct EvolveRequest {
    pub owner: u32,
    pub parts: Parts,
    pub build: String,
    pub client: PathBuf,
    pub tui: PathBuf,
}

impl EvolveRequest {
    pub fn owner(&self) -> u32 {
        self.owner
    }
}

/// A validated staged pair, ready for the selected handoff.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub request: EvolveRequest,
    pub client: PathBuf,
    pub tui: PathBuf,
}

/// What the front-end needs to replace itself and its client.
#[derive(Debug, Clone)]
pub struct UiEvolve {
    pub build: String,
    pub client: PathBuf,
    pub tui: PathBuf,
    /// The server binary to keep when server evolution was not selected.
    pub server_bin: Option<PathBuf>,
}

/// Validates the staged pair and its reported build.
///
/// # Invariant
///
/// A request never executes a path merely because a server named it. Both files
/// must be regular binaries beside one another, and each must report the build
/// the request states.
pub async fn prepare(request: &EvolveRequest) -> anyhow::Result<Prepared> {
    let client = request
        .client
        .canonicalize()
        .with_context(|| format!("staged client {}", request.client.display()))?;
    let tui = request
        .tui
        .canonicalize()
        .with_context(|| format!("staged TUI {}", request.tui.display()))?;
    if client.parent() != tui.parent() {
        bail!("staged client and TUI must be beside one another");
    }
    if !program_named(&client, "gongga-client") {
        bail!("staged client is not a gongga-client binary");
    }
    if !program_named(&tui, "gongga-tui") {
        bail!("staged TUI is not a gongga-tui binary");
    }
    version_of(&client, &request.build).await?;
    version_of(&tui, &request.build).await?;
    Ok(Prepared {
        request: request.clone(),
        client,
        tui,
    })
}

fn program_named(path: &Path, stem: &str) -> bool {
    path.file_stem()
        .is_some_and(|name| name.to_string_lossy().starts_with(stem))
}

async fn version_of(path: &Path, wanted: &str) -> anyhow::Result<()> {
    let output = tokio::process::Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .with_context(|| format!("asking {} for its build", path.display()))?;
    anyhow::ensure!(
        output.status.success(),
        "{} --version exited with {}",
        path.display(),
        output.status
    );
    let said = String::from_utf8_lossy(&output.stdout);
    let reported = said.trim().split_whitespace().last().unwrap_or_default();
    anyhow::ensure!(
        reported == wanted,
        "{} reports build {:?}, not {wanted:?}",
        path.display(),
        said.trim()
    );
    Ok(())
}

/// Hands the UI pipes and client-home claim to a staged client.
///
/// # Invariant
///
/// The predecessor stays alive until the successor exits. It holds no reader or
/// writer on the UI pipes after spawning, but keeping the process alive preserves
/// the console lifetime the UI is waiting on.
pub async fn handoff_client(
    args: &Args,
    lock: &HomeLock,
    client: &Path,
    parts: Parts,
) -> anyhow::Result<()> {
    let predecessor = std::process::id();
    let owner = args.parent.unwrap_or(predecessor);
    let mut arguments = vec!["--parent".to_string(), owner.to_string()];
    arguments.extend(crate::child::window_arguments(args));
    let mut command = tokio::process::Command::new(client);
    if !parts.server
        && let Some(server) = crate::server::server_program(&crate::home_of(args)).ok()
    {
        command.env("GONGGA_SERVER_BIN", server);
    }
    command
        .args(arguments)
        .arg("--evolve-from")
        .arg(predecessor.to_string())
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(false);
    let mut child = command
        .spawn()
        .with_context(|| format!("starting staged client {}", client.display()))?;
    let successor = child
        .id()
        .ok_or_else(|| anyhow::anyhow!("staged client has no pid"))?;
    if let Err(error) = lock.handoff(successor) {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return Err(error);
    }
    let status = child
        .wait()
        .await
        .with_context(|| format!("waiting for staged client {successor}"))?;
    anyhow::ensure!(
        status.success(),
        "staged client {successor} exited with {status}"
    );
    Ok(())
}

/// The server binary whose lifetime an owned UI handoff must preserve.
pub fn kept_server(home: &Path, ours: bool, parts: Parts) -> Option<PathBuf> {
    match (ours, parts.server) {
        (true, false) => crate::server::server_program(home).ok(),
        _ => None,
    }
}
