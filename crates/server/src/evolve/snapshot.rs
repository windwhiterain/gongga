//! A disposable copy of a live home, for the successor's `--dry-run`.
//!
//! # Invariant
//!
//! Only what `--dry-run` reads is copied: the `ship` content checkout (holding the
//! home's config, git and skill packages), `blobs` (legacy `result_blob` JSON that
//! `9-to-10.py` reads), the `version` stamp, and `gongga.db` via SQLite's backup API.
//!
//! # Invariant
//!
//! Runtime locks, caches, logs, archives and per-session runtime/venv trees are
//! never read by `--dry-run` and are never copied: allowlisting keeps new home
//! directories out of the snapshot by default. Symlinks stay links, never targets.
//!
//! # Invariant
//!
//! The backup is one step (`step(-1)`), never a paged loop: SQLite restarts a
//! multi-step backup from page 0 when another connection modifies the source
//! between steps, so a paged copy of a live home can restart forever.
//!
//! See `docs/notes/server-evolve.md`.

use std::path::Path;

/// Home directories `--dry-run` reads: `ship` (config, content, git) and `blobs`.
const NEEDED_DIRS: [&str; 2] = ["ship", "blobs"];

/// Home files `--dry-run` reads (`migrate` scripts are fetched into the copy itself).
const NEEDED_FILES: [&str; 1] = ["version"];

/// Copies what `--dry-run` reads from `home` into a fresh `dest`.
///
/// # Invariant
///
/// `gongga.db` is snapshotted through SQLite's one-step backup API so a live WAL
/// cannot make a torn copy. A file missing from `home` (`blobs`, `version` in a
/// fresh home) is absent from `dest` too, never an error.
pub(crate) fn copy(home: &Path, dest: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(home.is_dir(), "home {} is not a directory", home.display());
    anyhow::ensure!(
        !dest.exists(),
        "snapshot destination {} already exists",
        dest.display()
    );
    std::fs::create_dir_all(dest)?;
    for name in NEEDED_DIRS {
        let source = home.join(name);
        if std::fs::symlink_metadata(&source).is_ok() {
            copy_entry(&source, &dest.join(name))?;
        }
    }
    for name in NEEDED_FILES {
        let source = home.join(name);
        if source.is_file() {
            std::fs::copy(&source, dest.join(name))?;
        }
    }
    let database = home.join("gongga.db");
    if database.is_file() {
        let reader = rusqlite::Connection::open_with_flags(
            &database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let mut writer = rusqlite::Connection::open(dest.join("gongga.db"))?;
        let backup = rusqlite::backup::Backup::new(&reader, &mut writer)?;
        // One step; a busy or locked answer is a refusal, never a retry.
        match backup.step(-1)? {
            rusqlite::backup::StepResult::Done => {}
            other => anyhow::bail!(
                "the snapshot of {} did not finish in one step ({other:?})",
                database.display()
            ),
        }
    }
    Ok(())
}

/// Copies one entry from an allowlisted directory, keeping symlinks as links.
fn copy_entry(source: &Path, target: &Path) -> anyhow::Result<()> {
    let kind = std::fs::symlink_metadata(source)?.file_type();
    if kind.is_symlink() {
        relink(source, target)?;
    } else if kind.is_dir() {
        std::fs::create_dir_all(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy_entry(&entry.path(), &target.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(source, target)?;
    }
    Ok(())
}

/// Re-makes a symlink as a link, never a copy of its target.
#[cfg(unix)]
fn relink(source: &Path, target: &Path) -> anyhow::Result<()> {
    let pointed = std::fs::read_link(source)?;
    std::os::unix::fs::symlink(pointed, target)?;
    Ok(())
}

#[cfg(windows)]
fn relink(source: &Path, target: &Path) -> anyhow::Result<()> {
    let pointed = std::fs::read_link(source)?;
    let is_dir = std::fs::metadata(source)
        .map(|m| m.is_dir())
        .unwrap_or(false);
    if is_dir {
        std::os::windows::fs::symlink_dir(pointed, target)?;
    } else {
        std::os::windows::fs::symlink_file(pointed, target)?;
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn relink(_source: &Path, _target: &Path) -> anyhow::Result<()> {
    anyhow::bail!("symlinks are unsupported on this platform")
}
