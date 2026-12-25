//! A disposable copy of a live home, for the successor's `--dry-run`.
//!
//! # Invariant
//!
//! The database is snapshotted with SQLite's backup API, so a live WAL is a
//! consistent snapshot rather than a racing file copy. Runtime lock/address
//! files are not part of the snapshot: the copy must look like a home nobody
//! has claimed, which is exactly what the dry run validates.
//!
//! # Invariant
//!
//! The backup is one step (`step(-1)`), never a paged loop: SQLite restarts a
//! multi-step backup from page 0 when another connection modifies the source
//! between steps, so a paged copy of a live home can restart forever. One step
//! holds the source's read transaction to the end and cannot be restarted.

use std::path::Path;

/// Files a running server owns that a snapshot must not carry.
const RUNTIME_FILES: [&str; 5] = [
    "gongga.db",
    "gongga.db-wal",
    "gongga.db-shm",
    "server.lock",
    "server.http",
];

/// Copies `home` to a fresh `dest`, database via one backup step.
pub(crate) fn copy(home: &Path, dest: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(home.is_dir(), "home {} is not a directory", home.display());
    anyhow::ensure!(
        !dest.exists(),
        "snapshot destination {} already exists",
        dest.display()
    );
    std::fs::create_dir_all(dest)?;
    copy_tree(home, dest)?;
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

/// One directory level: entries copied, symlinks re-made as links, runtime
/// files skipped wherever they appear.
fn copy_tree(from: &Path, to: &Path) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if RUNTIME_FILES.iter().any(|skip| name == *skip) {
            continue;
        }
        let source = entry.path();
        let target = to.join(&name);
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            relink(&source, &target)?;
        } else if kind.is_dir() {
            std::fs::create_dir_all(&target)?;
            copy_tree(&source, &target)?;
        } else {
            std::fs::copy(&source, &target)?;
        }
    }
    Ok(())
}

/// Re-makes a symlink as a link, never a copy of its target: the dry run must
/// see the shape the real start sees.
#[cfg(unix)]
fn relink(source: &Path, target: &Path) -> anyhow::Result<()> {
    let pointed = std::fs::read_link(source)?;
    std::os::unix::fs::symlink(pointed, target)?;
    Ok(())
}

#[cfg(windows)]
fn relink(source: &Path, target: &Path) -> anyhow::Result<()> {
    let pointed = std::fs::read_link(source)?;
    // A junction reads as a directory symlink; re-make either kind by what
    // the target is.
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
