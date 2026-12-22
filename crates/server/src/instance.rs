//! Where this server runs, beside the claim it took. See `docs/notes/server-instance.md`.

use std::net::SocketAddr;
use std::path::Path;

/// The directory this server runs in, beside its claim.
///
/// # Invariant
///
/// Inherited from the starter, never chosen here. See `docs/notes/server-instance.md`.
pub(crate) fn record_dir(home: &Path) {
    let path = home.join("server.cwd");
    let written = std::env::current_dir()
        .map(|dir| format!("{}\n", dir.display()))
        .and_then(|text| std::fs::write(&path, text));
    if let Err(e) = written {
        tracing::warn!(
            path = %path.display(),
            error = %e,
            "cannot record the directory this server runs in; a handover cannot start its \
             successor from it"
        );
    }
}

/// The bound HTTP endpoint, written beside the pid claim for local probes and children.
///
/// # Invariant
///
/// `server.lock` remains pid-only. The kernel-assigned address is published separately
/// after the listener binds, so a reader never mistakes configuration for the endpoint.
pub(crate) fn record_http(home: &Path, addr: SocketAddr) {
    let path = home.join("server.http");
    let written = std::fs::write(&path, format!("{addr}\n"));
    if let Err(e) = written {
        tracing::warn!(
            path = %path.display(),
            error = %e,
            "cannot record the HTTP endpoint; a child cannot discover this server's cmd door"
        );
    }
}
