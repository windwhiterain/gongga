//! Resolving a raw link target against its window's session place.
//!
//! See `docs/notes/tui-links.md`.

use std::path::{Path, PathBuf};

use url::Url;

use super::{LinkPlace, LinkTarget};

/// Whether a server address names this process's own machine.
///
/// # Invariant
///
/// An omitted address is a locally started server; a non-loopback address is never
/// assumed local, so its paths take the R3 fetch path.
pub fn server_is_local(server: &Option<String>) -> bool {
    let Some(text) = server.as_deref().map(str::trim) else {
        return true;
    };
    if text.starts_with("localhost:") || text.starts_with("[::1]:") {
        return true;
    }
    text.parse::<std::net::SocketAddr>()
        .map(|addr| addr.ip().is_loopback())
        .unwrap_or(false)
}

#[derive(Debug)]
pub enum ResolvedLink {
    OpenUrl {
        url: String,
        label: String,
    },
    OpenPath {
        path: PathBuf,
        label: String,
    },
    FetchPath {
        canonical: String,
        file_name: String,
        label: String,
    },
}

struct PlacedPath {
    remote: Option<String>,
    path: String,
    local: bool,
}

/// Resolves one raw target without touching disk or opening anything.
///
/// # Invariant
///
/// `ResolvedLink::OpenPath` is produced only when the target machine is proven to
/// be this process's own machine (`local == true`). Every other machine's path is
/// a `FetchPath` carrying a canonical `remote://` spelling.
pub fn resolve(
    target: &LinkTarget,
    place: Option<&LinkPlace>,
    server_local: bool,
    local_cwd: &Path,
) -> Result<ResolvedLink, String> {
    match target {
        LinkTarget::Url { url } => {
            let parsed = Url::parse(url.trim()).map_err(|e| format!("bad link URL: {e}"))?;
            match parsed.scheme() {
                "http" | "https" | "mailto" => Ok(ResolvedLink::OpenUrl {
                    url: url.trim().to_string(),
                    label: url.trim().to_string(),
                }),
                scheme => Err(format!(
                    "links with scheme {scheme:?} cannot be opened here"
                )),
            }
        }
        LinkTarget::Path { path } => {
            let unwrapped = unwrap_destination(path);
            let path_text = if unwrapped
                .get(..5)
                .is_some_and(|head| head.eq_ignore_ascii_case("file:"))
            {
                let parsed = Url::parse(unwrapped)
                    .map_err(|e| format!("bad file link {unwrapped:?}: {e}"))?;
                let local_path = parsed
                    .to_file_path()
                    .map_err(|_| format!("file link has no local path: {unwrapped:?}"))?;
                local_path.to_string_lossy().into_owned()
            } else {
                unwrapped.to_string()
            };
            let (clean_path, _) = split_position(&path_text);
            let placed = place_path(clean_path, place, server_local, local_cwd)?;
            let label = path_text;
            if placed.local {
                Ok(ResolvedLink::OpenPath {
                    path: PathBuf::from(placed.path),
                    label,
                })
            } else {
                let machine = placed.remote.as_deref().unwrap_or("local");
                let canonical = format!("remote://{machine}/{}", placed.path);
                Ok(ResolvedLink::FetchPath {
                    canonical,
                    file_name: safe_file_name(&placed.path),
                    label,
                })
            }
        }
    }
}

fn unwrap_destination(raw: &str) -> &str {
    let text = raw.trim();
    text.strip_prefix('<')
        .and_then(|inner| inner.strip_suffix('>'))
        .unwrap_or(text)
}

fn place_path(
    clean: &str,
    place: Option<&LinkPlace>,
    server_local: bool,
    local_cwd: &Path,
) -> Result<PlacedPath, String> {
    if let Some(rest) = clean.strip_prefix("remote://") {
        let Some((name, tail)) = rest.split_once('/') else {
            return Err(format!("remote path names no machine or file: {clean:?}"));
        };
        if !is_absolute_path(tail) {
            let machine = if name.is_empty() { "local" } else { name };
            let hint = match tail.is_empty() {
                true => String::new(),
                false => format!(
                    "; did you mean {:?}?",
                    format!("remote://{machine}//{tail}")
                ),
            };
            return Err(format!("remote:// path must be absolute: {clean:?}{hint}"));
        }
        let local_name = name.is_empty()
            || name.eq_ignore_ascii_case("local")
            || name.eq_ignore_ascii_case("none");
        return Ok(if local_name {
            PlacedPath {
                remote: None,
                path: tail.to_string(),
                local: server_local,
            }
        } else {
            PlacedPath {
                remote: Some(name.to_string()),
                path: tail.to_string(),
                local: false,
            }
        });
    }

    let remote = place.and_then(|p| p.remote.clone());
    let local = remote.is_none() && server_local;
    if is_absolute_path(clean) {
        return Ok(PlacedPath {
            remote,
            path: clean.to_string(),
            local,
        });
    }
    let base = place
        .map(|p| p.cwd.trim())
        .filter(|cwd| !cwd.is_empty())
        .map(str::to_string)
        .or_else(|| local.then(|| local_cwd.to_string_lossy().into_owned()));
    let Some(base) = base else {
        return Err(format!(
            "relative path {clean:?} has no session directory to resolve against"
        ));
    };
    Ok(PlacedPath {
        remote,
        path: join_in_spelling(&base, clean),
        local,
    })
}

/// Joins two strings in the target directory's spelling, never host `PathBuf`.
fn join_in_spelling(base: &str, relative: &str) -> String {
    let base = base.trim_end_matches(['/', '\\']);
    if base.is_empty() {
        return format!("/{relative}");
    }
    let separator = if base.contains('\\') && !base.contains('/') {
        '\\'
    } else {
        '/'
    };
    format!("{base}{separator}{relative}")
}

fn safe_file_name(path: &str) -> String {
    let name = path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .next_back()
        .unwrap_or("download");
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
    if cleaned.is_empty() {
        "download".to_string()
    } else {
        cleaned
    }
}

/// Whether a written path starts at a root of its machine: `/x`, `\\server\share`,
/// or `C:\x` / `C:/x`.
///
/// # Invariant
///
/// By SPEC's spelling alone, never by this host's `Path`: a peer's path is judged in
/// its own spelling, so a Windows path is absolute to a Linux reader and the reverse.
pub(crate) fn is_absolute_path(text: &str) -> bool {
    if text.starts_with('/') {
        return text.chars().any(|c| c != '/');
    }
    if text.starts_with("\\\\") {
        let tail = &text[2..];
        return tail
            .split(['\\', '/'])
            .filter(|part| !part.is_empty())
            .count()
            >= 2;
    }
    let bytes = text.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
}

/// Splits a trailing `:line[:col]` locator without mistaking `C:` for one.
pub(crate) fn split_position(text: &str) -> (&str, Option<u32>) {
    let Some(last_colon) = text.rfind(':') else {
        return (text, None);
    };
    if last_colon <= 1 || !text[last_colon + 1..].bytes().all(|b| b.is_ascii_digit()) {
        return (text, None);
    }
    let Ok(line) = text[last_colon + 1..].parse::<u32>() else {
        return (text, None);
    };
    let before = &text[..last_colon];
    if let Some(prev_colon) = before.rfind(':')
        && prev_colon > 1
        && !before[prev_colon + 1..].is_empty()
        && before[prev_colon + 1..].bytes().all(|b| b.is_ascii_digit())
        && let Ok(_col) = before[prev_colon + 1..].parse::<u32>()
    {
        return (&before[..prev_colon], Some(line));
    }
    (before, Some(line))
}
