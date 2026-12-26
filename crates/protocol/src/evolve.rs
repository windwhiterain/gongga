//! Local handoff outcome receipt shared by `evolve swap`, client and TUI.
//! See `docs/notes/client-ui-evolve.md`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
