//! `gongga-server`: the harness backend, as a program of its own.
//!
//! See `docs/notes/server-main.md`.

use std::path::PathBuf;

use clap::{CommandFactory, FromArgMatches};

use gongga_server::{Args, LogFormat};

#[derive(Debug, clap::Parser)]
#[command(name = "gongga-server", about = "Gongga harness server")]
struct Command {
    /// Path to config.toml. Defaults to `$GONGGA_HOME/config.toml`.
    #[arg(long)]
    config: Option<PathBuf>,
    /// UDP address to listen on. Overrides `[server] bind`.
    #[arg(long)]
    bind: Option<String>,
    /// Model name. Overrides `[provider] model`.
    #[arg(long)]
    model: Option<String>,
    /// Path to bash. Overrides `GONGGA_BASH` and the detected shell.
    #[arg(long)]
    bash: Option<PathBuf>,
    /// Home for the database, config, logs, jobs and lock; beats `[server] home`.
    #[arg(long, value_name = "DIR")]
    home: Option<PathBuf>,
    /// Log filter, e.g. `gongga_server=debug`.
    #[arg(long, default_value = "info")]
    log: String,
    /// How each log line is written: text for a reader, json for a tool.
    #[arg(long, value_enum, default_value = "text")]
    log_format: LogFormat,
    /// Stop when this process ends: the window that started this server.
    #[arg(long, value_name = "PID")]
    parent: Option<u32>,
    /// The window's protocol; a mismatch is not followed. Absent means follow.
    #[arg(long, value_name = "PROTOCOL")]
    parent_protocol: Option<u32>,
    /// Stop whatever holds `--bind`; without it a taken port is an error.
    #[arg(long)]
    force: bool,
    /// Read the config the way a start would, say whether it parses, and exit.
    ///
    /// # Invariant
    ///
    /// A handover's question, not a user's: `evolve swap` runs this with the
    /// successor's binary against this home's config *before* it cancels the
    /// server that config belongs to. A field one build writes and the next one
    /// dropped is not a bad build -- it is a home left with no server, and a
    /// cancel cannot be taken back.
    #[arg(long)]
    check_config: bool,
    /// Validate a disposable home through migration and database open, then exit.
    #[arg(long, conflicts_with = "check_config")]
    dry_run: bool,
    /// Wait outside the old server for the home, then take it: the handover's
    /// successor mode, run by `evolve swap`.
    #[arg(long, value_name = "MANIFEST")]
    evolve_wait: Option<PathBuf>,
    /// Print this build's wire protocol number and exit, without a home or a child.
    #[arg(long, hide = true)]
    protocol_version: bool,
}

impl From<Command> for Args {
    fn from(c: Command) -> Self {
        Self {
            config: c.config,
            bind: c.bind,
            model: c.model,
            bash: c.bash,
            home: c.home,
            log: c.log,
            log_format: c.log_format,
            parent: c.parent,
            parent_protocol: c.parent_protocol,
            force: c.force,
            check_config: c.check_config,
            dry_run: c.dry_run,
            evolve_phase: None,
        }
    }
}

/// The words the user typed, which `gongga server --help` has to answer with.
fn spoken_name() -> Option<String> {
    std::env::var("GONGGA_NAME")
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

fn command() -> clap::Command {
    match spoken_name() {
        // `name` wants a `'static` str; this runs once, for the life of the process.
        Some(name) => {
            let name: &'static str = Box::leak(name.into_boxed_str());
            Command::command().name(name).bin_name(name)
        }
        None => Command::command(),
    }
}

fn main() -> anyhow::Result<()> {
    // SPEC's watchdog is this binary watching this binary; a question skips it.
    if !gongga_server::supervise::is_child() && !gongga_server::supervise::answers_alone() {
        std::process::exit(gongga_server::supervise::watch());
    }
    // Carries the build, which clap cannot know, and answers before any home.
    if std::env::args_os().any(|arg| arg == "--version" || arg == "-V") {
        // The same line the other two print: crate, version, build.
        println!("gongga-server {}", protocol::version_line());
        return Ok(());
    }
    let matches = command().get_matches();
    let command =
        Command::from_arg_matches(&matches).expect("clap already rejected what it could not parse");
    // The waiter is not a server: no runtime, no claim, no supervisor -- it
    // starts the new one.
    if let Some(manifest) = command.evolve_wait {
        return gongga_server::evolve::waiter::run(&manifest);
    }
    if command.protocol_version {
        println!("{}", protocol::PROTOCOL_VERSION);
        return Ok(());
    }
    let mut args: Args = command.into();
    args.evolve_phase = std::env::var_os("GONGGA_EVOLVE_PHASE").map(std::path::PathBuf::from);
    // A failure here is an explanation, not a crash: exit 2, which is not retried.
    match gongga_server::main(args) {
        Ok(()) => Ok(()),
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::exit(gongga_server::supervise::REFUSED);
        }
    }
}
