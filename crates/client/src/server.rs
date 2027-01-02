//! The server this program starts: where it is, and how it is started.
//!
//! See `docs/notes/cli-server.md`.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::Context;

use crate::commands::parse_args;
use crate::{Args, Connection, Endpoint, dial};

/// The command that starts a server.
const SERVE: &str = "serve";

/// The program that carries the server, and the variable that names one.
const SERVER: &str = "gongga-server";
const SERVER_BIN: &str = "GONGGA_SERVER_BIN";
/// The peer-side program a session's shells run under, when a build has one.
const RUNNER: &str = "gongga-runner";

/// The log a started server writes, and the only place its refusal is explained.
fn log_path(home: &Path) -> PathBuf {
    home.join("server.log")
}

/// Runs a server in this process's place, in the foreground.
///
/// # Invariant
///
/// Nothing of the client is left running: `serve` was asked for one port on
/// localhost, this home, no link -- and the console that started it belongs to
/// the server from here, exit code included.
pub fn serve(args: &Args, tokens: &[String]) -> anyhow::Result<()> {
    // SPEC: `serve <port> [--home <path>]`, from the same published spec a
    // front-end completes against.
    let spec = protocol::client_commands()
        .into_iter()
        .find(|c| c.name == "serve");
    let parsed = parse_args(tokens, spec.as_ref())?;
    let Some(port) = parsed.word("port") else {
        anyhow::bail!("serve needs a port: `{} serve <port>`", crate::typed_name());
    };
    let port: u16 = port
        .parse()
        .with_context(|| format!("parsing port {port:?}"))?;
    // The flag before the command name loses to `serve --home`: nearer is newer.
    let home = match parsed.word("home") {
        Some(named) => crate::home_dir(Some(&PathBuf::from(named))),
        None => crate::home_of(args),
    };
    let server = server_program(&home)?;
    // Before the server exists: its `current_exe()` is not the name a shell reaches.
    install_commands(&home, &server);
    let cmd = server_command(&server, &home, &format!("127.0.0.1:{port}"));
    take_over(cmd, &server)
}

/// Starts a server for `addr` when nothing answers there, and says whether it did.
///
/// See `docs/notes/cli-server.md`.
pub async fn ensure(home: &Path, addr: SocketAddr) -> anyhow::Result<bool> {
    if !starts_here(&addr) {
        return Ok(false);
    }
    if answers(home, addr).await {
        return Ok(false);
    }
    let pid = start(home, addr, None, None, None)?;
    // Only here: `ensure` is the one-shot path, whose stderr is being read.
    if let Some(pid) = pid {
        eprintln!(
            "started {SERVE} for {} (pid {pid}, log {})",
            home.display(),
            log_path(home).display()
        );
    }
    Ok(true)
}

/// Starts one without asking first, and answers the pid of the process it spawned.
///
/// # Invariant
///
/// The pid answers "did this window start the server it is talking to": it is the
/// watchdog's when one runs, where a greeting carries the server's.
///
/// # Invariant
///
/// `key` is what this process dials with, so a server may not mint its own; `None` lets
/// the home decide. See `docs/notes/cli-server.md`.
///
/// # Invariant
///
/// `evolve_phase` names the handoff baton this server is the successor of: it
/// reaches the successor as `GONGGA_EVOLVE_PHASE`, the same door the waiter
/// uses, so the successor settles the handoff and notices the session once it
/// binds. `None` is an ordinary start.
pub fn spawn(
    home: &Path,
    addr: SocketAddr,
    owner: Option<u32>,
    key: Option<&str>,
    evolve_phase: Option<&Path>,
) -> anyhow::Result<Option<u32>> {
    if !starts_here(&addr) {
        return Ok(None);
    }
    start(home, addr, owner, key, evolve_phase)
}

/// How long a server is given to honour `cancel` before this call gives up.
const CANCEL_GRACE: Duration = Duration::from_secs(5);
/// How often the process is asked whether it is gone.
const GONE_POLL: Duration = Duration::from_millis(100);

/// Stops whatever serves `addr`, so this process can start its own there.
///
/// # Invariant
///
/// Asks, and never kills: a process that will not take `cancel` is reported,
/// not terminated. Returns the pid that was serving.
///
/// # Invariant
///
/// The key is the one this process would *dial* with, never the home's: a client started
/// with `--key` proves it by using it. See `docs/notes/cli-server.md`.
pub async fn stop(conn: &Connection, home: &Path, addr: SocketAddr) -> anyhow::Result<Option<u32>> {
    if !starts_here(&addr) {
        return Ok(None);
    }
    let Some(key) = crate::resolve_key(conn).or_else(|| crate::key_of(home)) else {
        return Ok(None);
    };
    let Some((mut link, greeting)) = dial(Endpoint { addr, key }).await.ok() else {
        return Ok(None);
    };
    let pid = greeting.pid();
    link.cancel().await;
    if waits_out(pid, CANCEL_GRACE).await {
        return Ok(Some(pid));
    }
    // A server that will not stop still holds this home's lock; it is reported,
    // not killed.
    anyhow::bail!("the server on {addr} did not take cancel (pid {pid})")
}

/// Whether `pid` is gone before `grace` runs out.
async fn waits_out(pid: u32, grace: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + grace;
    loop {
        if !alive(pid) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(GONE_POLL).await;
    }
}

/// Whether `pid` is a live process.
///
/// # Invariant
///
/// A pid is not a process: one that has been reused answers yes and would keep a
/// stale server's place forever. Asking the machine is the only honest answer, so
/// a failure to ask counts as alive.
#[cfg(windows)]
pub fn alive(pid: u32) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
        fn WaitForSingleObject(handle: *mut std::ffi::c_void, milliseconds: u32) -> u32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        fn GetLastError() -> u32;
    }
    // SYNCHRONIZE grants only a liveness wait; access errors do not prove a process is dead.
    unsafe {
        let handle = OpenProcess(0x00100000, 0, pid);
        if handle.is_null() {
            return GetLastError() != 87;
        }
        let status = WaitForSingleObject(handle, 0);
        CloseHandle(handle);
        status != 0
    }
}

#[cfg(not(windows))]
pub fn alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .is_ok_and(|status| status.success())
}

/// Whether a server on `addr` is this machine's to start.
pub fn starts_here(addr: &SocketAddr) -> bool {
    addr.ip().is_loopback()
}

/// Asks the address whether it is serving, and hangs up if it is.
///
/// # Invariant
///
/// A refusal counts as an answer: a server that says no is there, and starting
/// another one for the same home would be the split this design refuses.
async fn answers(home: &Path, addr: SocketAddr) -> bool {
    let Some(key) = crate::key_of(home) else {
        return false;
    };
    match dial(Endpoint { addr, key }).await {
        Ok((link, _)) => {
            link.goodbye().await;
            true
        }
        Err(failure) => failure.is_fatal(),
    }
}

/// Starts a server in a process of its own, with its own log.
///
/// # Invariant
///
/// Nothing of this process goes with it: a server that died with its one-shot
/// caller would take the turn it just started down. The handles this process
/// *was given* are sealed too -- a window reads the client's stdout to learn the
/// client is gone, and an inherited write end keeps that from arriving. See
/// `console::seal_std_handles`.
fn start(
    home: &Path,
    addr: SocketAddr,
    owner: Option<u32>,
    key: Option<&str>,
    evolve_phase: Option<&Path>,
) -> anyhow::Result<Option<u32>> {
    let server = server_program(home)?;
    std::fs::create_dir_all(home).with_context(|| format!("creating {}", home.display()))?;
    // Before the server exists: its `current_exe()` is not the name a shell reaches.
    install_commands(home, &server);
    let log = log_path(home);
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .with_context(|| format!("opening {}", log.display()))?;
    let err = out.try_clone().context("duplicating the log handle")?;
    let mut cmd = command(&server, home, addr, owner);
    if let Some(key) = key {
        // The variable the server reads; a flag each way would be one spelling
        // more than the pair needs.
        cmd.env(crate::KEY_ENV, key);
    }
    if let Some(phase) = evolve_phase {
        // Invariant: a successor server settles the handoff it was started for:
        // the baton travels the way the waiter sends it.
        cmd.env("GONGGA_EVOLVE_PHASE", phase);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err));
    detach(&mut cmd);
    // The three above are the server's; the ones this process was given are not.
    console::seal_std_handles();
    let child = cmd
        .spawn()
        .with_context(|| format!("starting {}", server.display()))?;
    // Silent: a window that starts its own server owns the screen, and a line on
    // stderr lands in the middle of it.
    Ok(Some(child.id()))
}

/// What to start, before where its output goes.
fn command(server: &Path, home: &Path, addr: SocketAddr, owner: Option<u32>) -> Command {
    let mut cmd = server_command(server, home, &addr.to_string());
    if let Some(owner) = owner {
        // Nobody cancels once the window is gone; another protocol is not
        // followed. See `docs/notes/server-signal.md`.
        cmd.arg("--parent").arg(owner.to_string());
        cmd.arg("--parent-protocol")
            .arg(protocol::PROTOCOL_VERSION.to_string());
    }
    cmd
}

/// A server for `home` on `bind`, in the directory this process runs in.
///
/// # Invariant
///
/// Never `current_dir`: the child inherits where its starter runs, so a session
/// with no `--cwd` opens where the operator launched the window, not in the home
/// the binary was installed in. See `docs/notes/cli-server.md`.
fn server_command(server: &Path, home: &Path, bind: &str) -> Command {
    let mut cmd = Command::new(server);
    cmd.arg("--home").arg(home).arg("--bind").arg(bind);
    cmd
}

/// Where the program that carries the server is.
///
/// # Invariant
///
/// Three named places, never a search: an explicit `GONGGA_SERVER_BIN`, the
/// sibling of this program (a build tree and an install both hold the pair
/// together), then the copy in this home's `bin`. A `PATH` lookup would start
/// whichever build answered it, which is the skew the install exists to prevent.
pub(crate) fn server_program(home: &Path) -> anyhow::Result<PathBuf> {
    let named = std::env::var_os(SERVER_BIN).map(PathBuf::from);
    find_server(
        home,
        named.as_deref(),
        std::env::current_exe().ok().as_deref(),
    )
}

/// The three places themselves, so a test does not have to be argv[0].
fn find_server(home: &Path, named: Option<&Path>, me: Option<&Path>) -> anyhow::Result<PathBuf> {
    let mut tried = Vec::new();
    let candidates = named
        .map(Path::to_path_buf)
        .into_iter()
        .chain(
            me.and_then(Path::parent)
                .map(|dir| dir.join(bindir::file_name(SERVER))),
        )
        .chain([home.join("bin").join(bindir::file_name(SERVER))]);
    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
        tried.push(candidate);
    }
    anyhow::bail!(
        "no `{SERVER}` to start: looked in {tried:?}. Build it (`cargo build -p gongga-server`), \
         set {SERVER_BIN}, or start the server some other way"
    )
}

/// The server a home's `bin` holds, put there by whoever starts one.
///
/// # Invariant
///
/// The server only. The command is the home's Python shim, which the server writes
/// when it starts (`shell_command::command`); this program is a `gongga-client`, so
/// placing it under that name shadows the shim. See `docs/notes/client-server.md`.
fn install_commands(home: &Path, server: &Path) {
    let (Ok(me), Ok(server)) = (std::env::current_exe(), server.canonicalize()) else {
        eprintln!(
            "warning: cannot resolve the programs running now, so `{SERVER}` cannot be \
             installed in {}; a shell this home starts would reach the copy an earlier start left",
            home.display()
        );
        return;
    };
    install_server(home, &server);
    install_runner(home, &me);
}

/// The runner beside this program, kept in `<home>/bin` so it can be carried to a peer.
///
/// # Invariant
///
/// Absent is normal: a build of the command layer alone has no runner, and a
/// target whose `runner` names a path on the peer never reads this copy. The
/// bundle carries all four programs, which is what puts one here to copy.
fn install_runner(home: &Path, me: &Path) {
    let Some(sibling) = me.parent().map(|dir| dir.join(bindir::file_name(RUNNER))) else {
        return;
    };
    if !sibling.is_file() {
        return;
    }
    if let Err(e) = place(home, RUNNER, &sibling) {
        eprintln!(
            "warning: cannot install `{RUNNER}` in {}: {e}; a session on a remote target needs \
             that program on the peer",
            home.join("bin").display()
        );
    }
}

/// The server landing in `<home>/bin`, its path already resolved.
fn install_server(home: &Path, server: &Path) {
    if let Err(e) = place(home, SERVER, server) {
        // A copy in use is not worth a red line; missing is the case to report.
        if home.join("bin").join(bindir::file_name(SERVER)).is_file() {
            return;
        }
        eprintln!(
            "warning: cannot install `{SERVER}` in {}: {e}",
            home.join("bin").display()
        );
    }
}

/// Puts `program` at `<home>/bin/<name>`, refreshed when it is not this build.
///
/// See `docs/notes/cli-server.md`.
fn place(home: &Path, name: &str, program: &Path) -> std::io::Result<PathBuf> {
    match bindir::install(&home.join("bin"), name, bindir::Source::File(program))? {
        bindir::Outcome::Pinned { installed, why } => {
            eprintln!(
                "warning: `{name}` in {} is {}; {why}",
                home.join("bin").display(),
                installed.display()
            );
            Ok(installed)
        }
        outcome => Ok(outcome.path().to_path_buf()),
    }
}

/// Gives this process's console to `server`, and reports how it ended.
///
/// # Invariant
///
/// `serve` is one command, one console and one exit code: where the platform can
/// replace this process image it does (`exec`), and where it cannot (Windows) the
/// child inherits all three stdio handles and this process only waits. Either way
/// nothing of the client runs alongside the server.
fn take_over(cmd: Command, server: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let mut cmd = cmd;
        let error = cmd.exec();
        Err(error).with_context(|| format!("running {}", server.display()))
    }
    #[cfg(not(unix))]
    {
        let mut cmd = cmd;
        let status = cmd
            .status()
            .with_context(|| format!("running {}", server.display()))?;
        if status.success() {
            Ok(())
        } else {
            // The code matters to a script that started `serve`: it is the
            // server's verdict, not this program's opinion of it.
            std::process::exit(status.code().unwrap_or(1));
        }
    }
}

/// Puts the child outside this process's console and group.
///
/// See `docs/notes/cli-server.md`.
fn detach(cmd: &mut Command) {
    #[cfg(windows)]
    {
        /// A Ctrl-C in this process's group is not the child's business.
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        console::apply(cmd, CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
}
