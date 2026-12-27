//! Local handoff outcome receipt and phase baton shared by `evolve swap`,
//! client and TUI. See `docs/notes/client-ui-evolve.md`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// One step of a handoff, recorded in the stamp's phase file in order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandoffStep {
    pub phase: HandoffPhase,
    pub pid: u32,
    #[serde(default)]
    pub detail: String,
}

/// The phases one handoff passes, in order.
///
/// # Invariant
///
/// `requested` -> `ready` -> `committed` -> `served` -> `settled`, with `failed`
/// recorded beside them when a step refuses. A phase file exists iff a
/// phase-aware swap started the handoff; its absence marks a handoff begun by a
/// build that predates phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffPhase {
    Requested,
    Ready,
    Committed,
    Served,
    Settled,
    Failed,
}

/// The durable baton of one handoff: the session it reports to and the steps
/// reached so far.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HandoffPhases {
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub steps: Vec<HandoffStep>,
}

impl HandoffPhases {
    pub fn reached(&self, phase: HandoffPhase) -> bool {
        self.steps.iter().any(|step| step.phase == phase)
    }
}

/// Reads a phase file, or `None` when absent or not yet a complete write.
pub fn read_phase(path: &Path) -> Option<HandoffPhases> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Starts a phase file at `requested`, carrying the session every later step
/// keeps.
pub fn begin_phase(
    path: &Path,
    session: Option<&str>,
    pid: u32,
    detail: &str,
) -> std::io::Result<HandoffPhases> {
    let phases = HandoffPhases {
        session: session.map(str::to_string),
        steps: vec![HandoffStep {
            phase: HandoffPhase::Requested,
            pid,
            detail: detail.to_string(),
        }],
    };
    write_phases(path, &phases)?;
    Ok(phases)
}

/// Appends one step to a phase file, keeping the session and earlier steps.
///
/// # Invariant
///
/// The write is a temp file in the same directory renamed onto the target, so a
/// reader sees a whole handoff and never a half one. A repeated phase is a
/// no-op, and `failed` never erases the steps already reached.
pub fn mark_phase(
    path: &Path,
    phase: HandoffPhase,
    pid: u32,
    detail: &str,
) -> std::io::Result<HandoffPhases> {
    let mut phases = read_phase(path).unwrap_or_default();
    if phases.steps.last().is_some_and(|last| last.phase == phase) {
        return Ok(phases);
    }
    phases.steps.push(HandoffStep {
        phase,
        pid,
        detail: detail.to_string(),
    });
    write_phases(path, &phases)?;
    Ok(phases)
}

/// Records a refusal unless the handoff already settled.
///
/// # Invariant
///
/// `failed` is information beside the baton, never a rewrite of a committed
/// handoff: a failure after `committed` does not hide the steps that were
/// reached.
pub fn fail_phase(path: &Path, pid: u32, detail: &str) -> std::io::Result<HandoffPhases> {
    let mut phases = read_phase(path).unwrap_or_default();
    if phases.reached(HandoffPhase::Settled) {
        return Ok(phases);
    }
    if phases
        .steps
        .last()
        .is_some_and(|last| last.phase == HandoffPhase::Failed)
    {
        return Ok(phases);
    }
    phases.steps.push(HandoffStep {
        phase: HandoffPhase::Failed,
        pid,
        detail: detail.to_string(),
    });
    write_phases(path, &phases)?;
    Ok(phases)
}

fn write_phases(path: &Path, phases: &HandoffPhases) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = tmp_path(path, 0);
    let text = serde_json::to_vec(phases).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, text)?;
    let renamed = std::fs::rename(&tmp, path);
    if renamed.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    renamed
}

/// One handoff's outcome. The writer's pid lets `swap` prove a success still has
/// a live process behind it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandoffReceipt {
    pub ok: bool,
    pub pid: u32,
    pub message: String,
}

/// Reads one receipt, or `None` while none has been written (or a writer's
/// rename has not happened yet).
pub fn read_receipt(path: &Path) -> Option<HandoffReceipt> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Writes a receipt if no writer has written one at `path` yet.
///
/// # Invariant
///
/// One outcome per handoff: first writer wins. `hard_link` to `path` is an
/// atomic create-only-if-absent step on Windows and unix; an existing `path`
/// is left untouched and answers `Ok(())`. The temporary file lives beside
/// `path` so the hard link never crosses volumes.
pub fn write_receipt(path: &Path, ok: bool, pid: u32, message: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = tmp_path(path, pid);
    let text = serde_json::to_vec(&HandoffReceipt {
        ok,
        pid,
        message: message.to_string(),
    })
    .map_err(std::io::Error::other)?;
    std::fs::write(&tmp, text)?;
    let linked = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn tmp_path(path: &Path, pid: u32) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "receipt".to_string());
    path.with_file_name(format!(
        "{name}.{pid}.{}.tmp",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|span| span.as_nanos())
            .unwrap_or(0)
    ))
}
