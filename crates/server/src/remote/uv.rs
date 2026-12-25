//! The peer's `uv`: its place, answered by `crate::uv`'s find-or-fetch.

use std::path::{Path, PathBuf};

pub(crate) use crate::uv::WAIT;

/// The peer's home, when the runner can name it.
///
/// # Invariant
///
/// The runner reports this in its greeting so the server places a skill runtime in
/// the peer's own `.gongga`, never in a path spelled on this machine.
pub(crate) fn home() -> Option<PathBuf> {
    let named = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(named)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .filter(|path| !path.as_os_str().is_empty())
}

/// The peer's home in the slash spelling every remote path uses.
pub(crate) fn home_spelling() -> Option<String> {
    home().map(|path| spelling(&path))
}

/// One path in the spelling a remote reply uses: forward slashes on every platform.
pub(crate) fn spelling(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Where this peer keeps the `uv` it fetched: `<peer home>/.gongga/bin/uv(.exe)`.
fn place() -> Result<crate::uv::Place, String> {
    let home = home().ok_or_else(|| "the peer could not name its home directory".to_string())?;
    let name = crate::uv::binary_name();
    let managed = home.join(".gongga").join("bin").join(name);
    Ok(crate::uv::Place {
        candidates: vec![
            managed.clone(),
            home.join(".local").join("bin").join(name),
            home.join(".cargo").join("bin").join(name),
        ],
        managed,
    })
}

/// `uv` on the peer: PATH first, then this build's managed copy, then a download.
///
/// # Invariant
///
/// The cache is per runner connection, and a cached path is used only while that
/// file still exists; a binary removed underneath the connection is fetched again.
pub(crate) async fn ensure(cache: &tokio::sync::Mutex<Option<PathBuf>>) -> Result<PathBuf, String> {
    let mut held = cache.lock().await;
    if let Some(path) = held.as_ref().filter(|path| path.is_file()) {
        return Ok(path.clone());
    }
    if let Some(path) = crate::uv::on_path() {
        *held = Some(path.clone());
        return Ok(path);
    }
    let path = crate::uv::find(&place()?).await?;
    *held = Some(path.clone());
    Ok(path)
}
