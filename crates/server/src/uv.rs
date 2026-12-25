//! Finding or fetching `uv` for the machine that runs a Python surface.
//!
//! See `docs/notes/server-remote.md`.
//!
//! # Invariant
//!
//! A machine that has no `uv` gets this build's official standalone release into
//! its own managed directory (`<home>/bin` here, `<peer home>/.gongga/bin` on a
//! peer). Nothing is installed into a shared location, and a failed download leaves
//! no runnable copy behind: the staged binary is verified before its atomic rename.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// How long one `uv` install may take before the request answers.
///
/// # Invariant
///
/// This is the network clock for the one request that can download a program, not a
/// budget on a skill call: the download owns its stage directory and a later call
/// can find the completed binary without downloading again.
pub(crate) const WAIT: Duration = Duration::from_secs(300);

/// One machine's `uv` places: the path this build owns and the copies already there.
pub(crate) struct Place {
    pub managed: PathBuf,
    pub candidates: Vec<PathBuf>,
}

/// `uv` on a machine: PATH first, then its candidate dirs, then a download.
pub(crate) async fn find(place: &Place) -> Result<PathBuf, String> {
    if let Some(path) = on_path() {
        return Ok(path);
    }
    for candidate in &place.candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }
    let target = &place.managed;
    let dir = target
        .parent()
        .ok_or_else(|| format!("{} has no directory", target.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
    let stage = dir.join(format!(".uv-install-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&stage)
        .map_err(|e| format!("could not make {}: {e}", stage.display()))?;
    let outcome = install(&stage, target).await;
    let _ = std::fs::remove_dir_all(&stage);
    outcome?;
    Ok(target.clone())
}

/// The `uv` PATH already offers, when it is a file.
pub(crate) fn on_path() -> Option<PathBuf> {
    which::which("uv").ok().filter(|path| path.is_file())
}

/// The local machine's managed `uv`: `<home>/bin/uv(.exe)`, the directory this home's
/// shells already read first.
pub(crate) fn local_place(home: &Path) -> Place {
    let name = binary_name();
    let managed = home.join("bin").join(name);
    Place {
        candidates: vec![
            managed.clone(),
            home.join(".local").join("bin").join(name),
            home.join(".cargo").join("bin").join(name),
        ],
        managed,
    }
}

/// The one local `uv` this process found at startup.
static LOCAL: OnceLock<PathBuf> = OnceLock::new();

/// Finds or fetches this machine's `uv` before the config that reads for it is loaded.
///
/// # Invariant
///
/// The answer is remembered for every later reader of `config::detect_uv`; a failed
/// attempt is not stored, so the next call may try again.
pub(crate) async fn warm(home: &Path) -> Result<PathBuf, String> {
    let path = find(&local_place(home)).await?;
    let _ = LOCAL.set(path.clone());
    Ok(path)
}

/// The local `uv` this process found, or PATH's own before `warm` has run.
pub(crate) fn local() -> Option<PathBuf> {
    LOCAL.get().cloned().or_else(|| which::which("uv").ok())
}

/// The release archive this platform runs, and whether it is a zip.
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
                "no standalone uv release is named for this platform ({os}/{arch})"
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

pub(crate) fn binary_name() -> &'static str {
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
