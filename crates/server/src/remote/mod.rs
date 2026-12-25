//! One machine's shells, driven over a stdio runner process.
//!
//! See `docs/notes/server-remote.md`.

pub mod endpoint;
pub mod pick;
pub mod protocol;
pub mod runner;
pub mod transport;
pub mod uv;

pub use endpoint::{Endpoint, Reach};
pub use transport::{CloseReport, Runner, ShellControl, ShellHandle};
