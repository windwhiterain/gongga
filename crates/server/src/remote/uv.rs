//! Finding or fetching `uv` on the peer that runs a remote skill.
//!
//! See `docs/notes/server-remote.md`.
//!
//! # Invariant
//!
//! A peer that has no `uv` gets this build's official standalone release into
//! `<peer home>/.gongga/bin/uv` (`.exe` on Windows). Nothing is installed into a
//! shared location, nothing is modified on `PATH`, and a failed download leaves no
//! runnable copy behind: the staged binary is verified before its atomic rename.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// How long one peer-side `uv` install may take before the request answers.
///
/// # Invariant
///
/// This is the network clock for the one request that can download a program, not a
/// budget on a skill call: the download owns its stage directory and a later call
/// can find the completed binary without downloading again.
pub(crate) const WAIT: Duration = Duration::from_secs(300);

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
    let path = locate().await?;
    *held = Some(path.clone());
    Ok(path)
}

async fn locate() -> Result<PathBuf, String> {
    if let Ok(path) = which::which("uv")
        && path.is_file()
    {
        return Ok(path);
    }
    let home = home().ok_or_else(|| "the peer could not name its home directory".to_string())?;
    let name = binary_name();
    for candidate in [
        managed(&home),
        home.join(".local").join("bin").join(name),
        home.join(".cargo").join("bin").join(name),
    ] {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    let target = managed(&home);
    let dir = target
        .parent()
        .ok_or_else(|| format!("{} has no directory", target.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
    let stage = dir.join(format!(".uv-install-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&stage)
        .map_err(|e| format!("could not make {}: {e}", stage.display()))?;
    let outcome = install(&stage, &target).await;
    let _ = std::fs::remove_dir_all(&stage);
    outcome?;
    Ok(target)
}

/// Where this machine's own download lives; the PATH is never changed for it.
fn managed(home: &Path) -> PathBuf {
    home.join(".gongga")
        .join("bin")
        .join(if cfg!(windows) { "uv.exe" } else { "uv" })
}

/// The release archive this peer's platform runs, and whether it is a zip.
fn asset() -> Result<(&'static str, bool), String> {
    let pair = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => ("uv-x86_64-pc-windows-msvc.zip", true),
        ("windows", "aarch64") => ("uv-aarch64-pc-windows-msvc.zip", true),
        ("windows", "x86") => ("uv-i686-pc-windows-msvc.zip", true),
        ("linux", "x86_64") => ("uv-x86_64-unknown-linux-gnu.tar.gz", false),
        ("linux", "aarch64") => ("uv-aarch64-unknown-linux-gnu.tar.gz", false),
        ("linux", "x86") => ("uv-i686-unknown-linux-gnu.tar.gz", false),
        ("macos", "x86_64") => ("uv-x86_64-apple-darwin.tar.gz", false),
        ("macos", "aarch64") => ("uv-aarch64-apple-darwin.tar.gz", false),
        (os, arch) => {
            return Err(format!(
                "no standalone uv release is named for this peer's platform ({os}/{arch})"
            ));
        }
    };
    Ok(pair)
}

/// Downloads, verifies and moves one `uv` into place; `stage` is removed by caller.
async fn install(stage: &Path, target: &Path) -> Result<(), String> {
    let (asset, zip) = asset()?;
    let url = format!("https://github.com/astral-sh/uv/releases/latest/download/{asset}");
    let archive = stage.join(asset);
    let want = fetch_sha(&format!("{url}.sha256")).await?;
    let http = client()?;
    let response = http
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("could not reach {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("{url} answered HTTP {}", response.status()));
    }
    let mut file = tokio::fs::File::create(&archive)
        .await
        .map_err(|e| format!("could not create {}: {e}", archive.display()))?;
    let mut digest = Sha256::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("downloading {url} failed: {e}"))?;
        digest.update(&bytes);
        file.write_all(&bytes)
            .await
            .map_err(|e| format!("writing {} failed: {e}", archive.display()))?;
    }
    file.flush()
        .await
        .map_err(|e| format!("writing {} failed: {e}", archive.display()))?;
    drop(file);
    let got = hex::encode(digest.finalize());
    if !got.eq_ignore_ascii_case(&want) {
        return Err(format!(
            "the uv archive from {url} has sha256 {got}, expected {want}"
        ));
    }
    let extracted = stage.join("extract");
    std::fs::create_dir_all(&extracted)
        .map_err(|e| format!("could not make {}: {e}", extracted.display()))?;
    extract(&archive, &extracted, zip).await?;
    let found = find_uv(&extracted)
        .ok_or_else(|| format!("the uv archive held no {} binary", binary_name()))?;
    let checked = tokio::process::Command::new(&found)
        .arg("--version")
        .output()
        .await
        .map_err(|e| format!("the downloaded uv would not start: {e}"))?;
    if !checked.status.success() {
        return Err(format!(
            "the downloaded uv exited {} on --version: {}",
            checked.status,
            String::from_utf8_lossy(&checked.stderr).trim()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&found, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("could not mark uv executable: {e}"))?;
    }
    match std::fs::rename(&found, target) {
        Ok(()) => Ok(()),
        // Another connection installed the same copy first; it is the same release.
        Err(_) if target.is_file() => Ok(()),
        Err(error) => Err(format!("could not place {}: {error}", target.display())),
    }
}

/// The HTTP client for the release fetch, bounded by the same install clock.
fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(WAIT)
        .build()
        .map_err(|e| format!("could not build the uv download client: {e}"))
}

async fn fetch_sha(url: &str) -> Result<String, String> {
    let response = client()?
        .get(url)
        .send()
        .await
        .map_err(|e| format!("could not reach {url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("{url} answered HTTP {}", response.status()));
    }
    let text = response
        .text()
        .await
        .map_err(|e| format!("reading {url} failed: {e}"))?;
    text.split_whitespace()
        .next()
        .filter(|token| token.len() == 64)
        .map(str::to_string)
        .ok_or_else(|| format!("{url} carried no sha256 digest"))
}

fn binary_name() -> &'static str {
    if cfg!(windows) { "uv.exe" } else { "uv" }
}

async fn extract(archive: &Path, into: &Path, zip: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        if zip {
            let script = format!(
                "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                power_shell_text(&archive.to_string_lossy()),
                power_shell_text(&into.to_string_lossy())
            );
            let output = tokio::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .output()
                .await
                .map_err(|e| format!("could not start PowerShell to extract uv: {e}"))?;
            return if output.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "PowerShell could not extract {}: {}",
                    archive.display(),
                    String::from_utf8_lossy(&output.stderr).trim()
                ))
            };
        }
    }
    let _ = zip;
    let output = tokio::process::Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .output()
        .await
        .map_err(|e| format!("could not start tar to extract uv: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "tar could not extract {}: {}",
            archive.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(windows)]
fn power_shell_text(text: &str) -> String {
    text.replace('\'', "''")
}

fn find_uv(at: &Path) -> Option<PathBuf> {
    let wanted = binary_name();
    let entries = std::fs::read_dir(at).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && entry.file_name().to_string_lossy() == wanted {
            return Some(path);
        }
        if path.is_dir()
            && let Some(found) = find_uv(&path)
        {
            return Some(found);
        }
    }
    None
}
