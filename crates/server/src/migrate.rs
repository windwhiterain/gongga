//! Bringing a home's database up to the version this build expects.
//!
//! See `docs/notes/server-migrate.md`.
//!
//! # Invariant
//!
//! A migrator runs before the database is opened, exits zero, and only then does
//! the version file move. A step that failed is therefore run again on the next
//! start, which is why every migrator has to be safe to run twice.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};

/// The version this build reads and writes.
pub const VERSION: u32 = 15;

/// The file that says what version a home is at.
///
/// # Invariant
///
/// Missing means 0: a home this server has never migrated is the one it was
/// created by.
const STAMP: &str = "version";

/// Where fetched migrators land, so the next start runs the same bytes.
const DIRECTORY: &str = "migrate";

/// What one start did, for the log line.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The version the home was at when the process started.
    pub from: u32,
    /// The steps that ran, in order, as `0-to-1`.
    pub steps: Vec<String>,
}

/// The version a home is at: 0 when it has never been migrated.
pub fn version(home: &Path) -> u32 {
    std::fs::read_to_string(home.join(STAMP))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

/// Runs every step between this home's version and [`VERSION`].
pub fn bring_forward(home: &Path, db: &Path) -> anyhow::Result<Report> {
    let mut report = Report {
        from: version(home),
        ..Default::default()
    };
    if report.from >= VERSION {
        return Ok(report);
    }
    // A home with no database has nothing to migrate: it is this build's first start.
    if !db.is_file() && !home.join(STAMP).is_file() {
        write_version(home, VERSION)?;
        return Ok(Report {
            from: VERSION,
            ..Default::default()
        });
    }
    for step in report.from..VERSION {
        let script = fetch(home, step)?;
        run(&script, home, db)?;
        // Only once it exited zero: a failed step is run again next start.
        write_version(home, step + 1)?;
        report.steps.push(format!("{step}-to-{}", step + 1));
    }
    Ok(report)
}

fn write_version(home: &Path, version: u32) -> anyhow::Result<()> {
    std::fs::write(home.join(STAMP), format!("{version}\n"))
        .with_context(|| format!("recording version {version} in {}", home.display()))
}

/// The migrator for one step, materialised inside the home.
fn fetch(home: &Path, from: u32) -> anyhow::Result<PathBuf> {
    let name = format!("{from}-to-{}.py", from + 1);
    let path = format!("{DIRECTORY}/{name}");
    let target = home.join(DIRECTORY).join(&name);
    let bytes = blob(home, &path)?
        .or_else(|| newest_blob(home, &path))
        .or_else(|| checkout_copy(home, &path))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "this home is at version {from} and needs `{path}`, which is neither in the \
                 shipped content ({}) nor anywhere else this server can reach: start the server \
                 where the content repository answers, or ship the step",
                crate::ship::resolved_commit()
                    .unwrap_or_else(|| "nothing resolved this start".to_string())
            )
        })?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {} for the migrator", parent.display()))?;
    }
    std::fs::write(&target, bytes)
        .with_context(|| format!("writing the migrator to {}", target.display()))?;
    Ok(target)
}

/// The path as the content this start resolved has it.
fn blob(home: &Path, path: &str) -> anyhow::Result<Option<Vec<u8>>> {
    let Some(commit) = crate::ship::resolved_commit() else {
        return Ok(None);
    };
    let fork = crate::fork::Fork::at(&crate::ship::checkout(home));
    if !fork.exists() {
        return Ok(None);
    }
    Ok(fork.blob(&commit, path))
}

/// The path as the newest commit in the cache has it: a home behind needs the
/// file, not the argument about the pin.
fn newest_blob(home: &Path, path: &str) -> Option<Vec<u8>> {
    let fork = crate::fork::Fork::at(&crate::ship::checkout(home));
    if !fork.exists() {
        return None;
    }
    let listed = crate::fork::git(fork.dir(), &["rev-list", "--all", "--", path]);
    if !listed.status.success() {
        return None;
    }
    for commit in String::from_utf8_lossy(&listed.stdout).lines() {
        let commit = commit.trim();
        if commit.is_empty() {
            continue;
        }
        if let Some(bytes) = fork.blob(commit, path) {
            return Some(bytes);
        }
    }
    None
}

/// A local checkout the pin names: `url` may be a path rather than a remote.
fn checkout_copy(home: &Path, path: &str) -> Option<Vec<u8>> {
    let url = PathBuf::from(&crate::ship::link().url);
    let _ = home;
    url.join(path)
        .is_file()
        .then(|| std::fs::read(url.join(path)).unwrap_or_default())
}

/// Runs one migrator: the home it may rewrite, and the database it changes.
fn run(script: &Path, home: &Path, db: &Path) -> anyhow::Result<()> {
    let (python, args) = interpreter(home)?;
    let output = Command::new(&python)
        .args(&args)
        .arg(script)
        .arg("--home")
        .arg(home)
        .arg("--db")
        .arg(db)
        .output()
        .with_context(|| format!("running {}", script.display()))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        bail!(
            "{} failed ({}): {}",
            script.display(),
            output.status,
            text.trim()
        );
    }
    if !text.trim().is_empty() {
        tracing::info!(migrator = %script.display(), said = %text.trim(), "migrator");
    }
    Ok(())
}

/// The runner this machine has, defaulting to the shipped uv project.
fn interpreter(home: &Path) -> anyhow::Result<(PathBuf, Vec<String>)> {
    let explicit = std::env::var_os("GONGGA_PYTHON")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let program = explicit
        .clone()
        .or_else(crate::config::detect_uv)
        .ok_or_else(|| {
            anyhow::anyhow!("a migrator needs uv on PATH, or GONGGA_PYTHON naming its runner")
        })?;
    let args = if explicit.is_some() {
        Vec::new()
    } else {
        crate::config::uv_project_args(home)
    };
    Ok((program, args))
}
