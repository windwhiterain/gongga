//! Sequential R3 snapshot fetching shared by pipe front-ends.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine as _;

use crate::render_wire::UiIntent;

struct ActiveFetch {
    file: File,
    path: PathBuf,
    canonical: String,
    label: String,
    offset: u64,
}

/// What one chunk answer advanced its snapshot to.
pub enum FetchProgress {
    Next(UiIntent),
    Open { path: PathBuf, label: String },
    Failed(String),
}

/// Owns one front-end instance's R3 snapshot directory and open fetches.
///
/// # Invariant
///
/// `run_root` is `{local_cwd}/.dev/opened-links/{dir_prefix}{pid}-{nanos}` for a
/// fixed alphanumeric `dir_prefix`, and is never mutated after construction.
pub struct SnapshotFetcher {
    run_root: PathBuf,
    dir_prefix: String,
    fetches: HashMap<u64, ActiveFetch>,
    next_request: u64,
}

impl SnapshotFetcher {
    /// Prepares the fetcher without touching disk; the directory is made on first fetch.
    pub fn new(local_cwd: &Path, tag: &str) -> Self {
        let tag: String = tag.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let tag = if tag.is_empty() {
            "ui".to_string()
        } else {
            tag
        };
        let dir_prefix = format!("{tag}-links-");
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let run_root = local_cwd
            .join(".dev")
            .join("opened-links")
            .join(format!("{dir_prefix}{}-{nanos}", std::process::id()));
        Self {
            run_root,
            dir_prefix,
            fetches: HashMap::new(),
            next_request: 0,
        }
    }

    /// Creates a new snapshot file and returns the first `FetchPath` intent.
    pub fn start(
        &mut self,
        canonical: String,
        file_name: String,
        label: &str,
    ) -> Result<UiIntent, String> {
        std::fs::create_dir_all(&self.run_root)
            .map_err(|error| format!("open {label}: cache directory: {error}"))?;
        self.next_request = self.next_request.saturating_add(1);
        let request = self.next_request;
        let path = self.run_root.join(format!("{request}-{file_name}"));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| format!("open {label}: snapshot file: {error}"))?;
        self.fetches.insert(
            request,
            ActiveFetch {
                file,
                path,
                canonical: canonical.clone(),
                label: label.to_string(),
                offset: 0,
            },
        );
        Ok(UiIntent::FetchPath {
            request,
            path: canonical,
            offset: 0,
        })
    }

    /// Accepts one chunk answer, asking for the next chunk or opening on EOF.
    ///
    /// # Invariant
    ///
    /// Chunks write strictly at the file's current offset; every failure drops the
    /// handle and deletes the partial file before returning `Failed`.
    pub fn receive(
        &mut self,
        request: u64,
        data: &str,
        next_offset: u64,
        eof: bool,
        error: Option<&str>,
    ) -> Option<FetchProgress> {
        let mut fetch = self.fetches.remove(&request)?;
        if let Some(reason) = error {
            return Some(self.fail(fetch, reason.to_string()));
        }
        let bytes = match base64::engine::general_purpose::STANDARD.decode(data.as_bytes()) {
            Ok(bytes) => bytes,
            Err(error) => {
                return Some(self.fail(fetch, format!("bad chunk encoding: {error}")));
            }
        };
        let expected = fetch.offset.saturating_add(bytes.len() as u64);
        if next_offset != expected || (!eof && bytes.is_empty()) {
            return Some(self.fail(fetch, "file chunks did not advance cleanly".to_string()));
        }
        if let Err(error) = fetch.file.write_all(&bytes) {
            return Some(self.fail(fetch, format!("write snapshot: {error}")));
        }
        if !eof {
            fetch.offset = next_offset;
            let canonical = fetch.canonical.clone();
            self.fetches.insert(request, fetch);
            return Some(FetchProgress::Next(UiIntent::FetchPath {
                request,
                path: canonical,
                offset: next_offset,
            }));
        }
        if let Err(error) = fetch.file.flush() {
            return Some(self.fail(fetch, format!("flush snapshot: {error}")));
        }
        drop(fetch.file);
        Some(FetchProgress::Open {
            path: fetch.path,
            label: fetch.label,
        })
    }

    fn fail(&mut self, fetch: ActiveFetch, reason: String) -> FetchProgress {
        drop(fetch.file);
        let _ = std::fs::remove_file(&fetch.path);
        FetchProgress::Failed(format!("fetch {}: {reason}", fetch.label))
    }

    /// Closes open files and removes only this instance's own cache directory.
    pub fn cleanup(&mut self) {
        self.fetches.clear();
        let safe_name = self
            .run_root
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(&self.dir_prefix));
        let safe_parent = self
            .run_root
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name == "opened-links");
        let safe_grandparent = self
            .run_root
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .is_some_and(|name| name == ".dev");
        if safe_name && safe_parent && safe_grandparent {
            let _ = std::fs::remove_dir_all(&self.run_root);
        }
    }
}

impl Drop for SnapshotFetcher {
    fn drop(&mut self) {
        self.cleanup();
    }
}
