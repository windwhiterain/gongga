//! The relay: one channel's program, and the two files the server talks to it with.
//!
//! See `docs/notes/server-channel.md`.
//!
//! # Invariant
//!
//! This process is what makes a channel outlive the server: it holds the child's
//! stdin, which nobody can re-open, and appends the child's output to a file. It is
//! started detached, so a `cancel` does not end it.

use anyhow::Context as _;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The pair's version: what the two files below mean.
///
/// # Invariant
///
/// Bumped when `Words` or `Status` changes in a way the other side would misread, and
/// only then. Compatibility is this number, never a build id: SPEC pairs the latest
/// *compatible protocol*, so two commits that left these alone still pair.
pub const PROTOCOL: u32 = 2;

/// The code a refusal uses: not a program that failed, a pair that cannot work.
pub const REFUSED: u8 = 3;

/// The words the program was started with, read once.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Words {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: PathBuf,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    /// Whether the program's stderr is its own file, `err`, and not more of `out`.
    #[serde(default)]
    pub split_streams: bool,
    /// The build that wrote this file, so a relay started by another build can say so.
    #[serde(default)]
    pub build: String,
}

/// What `status` says: enough to know a channel without this process.
///
/// # Invariant
///
/// Written in place, never by a rename: the relay owns this file, and a read that
/// lands mid-write parses as no JSON at all, so the reader looks again.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Status {
    /// The program's pid, so `del_job` can end a tree the relay no longer holds.
    pub pid: u32,
    pub started_at: i64,
    /// `None` while it runs.
    pub exit: Option<i32>,
    pub ended_at: Option<i64>,
}

/// How often `in` is looked at. The floor on a write's round trip.
const POLL: Duration = Duration::from_millis(50);

/// The program a name runs here: the environment's own, for the names it knows.
///
/// # Invariant
///
/// Resolved in this process's environment, because this process *is* the machine the
/// program runs on -- the same binary is the relay on a peer. A bare `PATH` name is not
/// enough on Windows, where `bash` is Git's. Python names are handled by `start`, which
/// runs them through `uv`.
fn program_of(name: &str) -> std::path::PathBuf {
    match name {
        "bash" => crate::detect::git_bash(),
        _ => None,
    }
    .unwrap_or_else(|| std::path::PathBuf::from(name))
}

/// The process handle is platform-specific, but the channel loop asks the same three
/// questions of either kind.
enum Process {
    Plain(std::process::Child),
    #[cfg(windows)]
    Restricted(crate::restricted::Owned),
}

/// A channel's program, and the streams this process holds of it.
struct Program {
    stdin: Option<Box<dyn Write + Send>>,
    stdout: Option<Box<dyn Read + Send>>,
    stderr: Option<Box<dyn Read + Send>>,
    process: Process,
    pid: u32,
}

impl Program {
    fn plain(mut child: std::process::Child) -> Self {
        let pid = child.id();
        Self {
            stdin: child
                .stdin
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Write + Send>),
            stdout: child
                .stdout
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
            stderr: child
                .stderr
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
            process: Process::Plain(child),
            pid,
        }
    }

    #[cfg(windows)]
    fn restricted(spawned: crate::restricted::Spawned) -> Self {
        let crate::restricted::Spawned {
            stdin,
            stdout,
            stderr,
            process,
            pid,
        } = spawned;
        Self {
            stdin: Some(Box::new(stdin)),
            stdout: Some(Box::new(stdout)),
            stderr: Some(Box::new(stderr)),
            process: Process::Restricted(process),
            pid,
        }
    }

    fn id(&self) -> u32 {
        self.pid
    }

    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        self.stdout.take()
    }

    fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>> {
        self.stderr.take()
    }

    fn write_stdin(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if let Some(stdin) = self.stdin.as_mut() {
            stdin.write_all(bytes)?;
            stdin.flush()?;
        }
        Ok(())
    }

    fn close_stdin(&mut self) {
        self.stdin = None;
    }

    fn try_wait(&mut self) -> std::io::Result<Option<i32>> {
        match &mut self.process {
            Process::Plain(child) => Ok(child.try_wait()?.and_then(|status| status.code())),
            #[cfg(windows)]
            Process::Restricted(child) => child.try_wait(),
        }
    }

    fn kill(&mut self) -> std::io::Result<()> {
        match &mut self.process {
            Process::Plain(child) => child.kill(),
            #[cfg(windows)]
            Process::Restricted(child) => child.kill(),
        }
    }

    /// The handle the spawner handed back, which is what a job is armed with.
    #[cfg(windows)]
    fn handle(&self) -> std::os::windows::io::RawHandle {
        match &self.process {
            Process::Plain(child) => {
                use std::os::windows::io::AsRawHandle as _;
                child.as_raw_handle()
            }
            Process::Restricted(child) => child.handle(),
        }
    }
}

/// Starts one channel's program, with the streams a channel is read through.
///
/// # Invariant
///
/// `all` uses the relay's identity. `read` uses the Windows restricted token and never
/// retries unrestricted. Python runs through uv in both modes.
fn start(words: &Words, read_only: bool) -> anyhow::Result<Program> {
    let python = matches!(words.program.as_str(), "python" | "python3");
    let program = if python {
        crate::detect::uv().ok_or_else(|| anyhow::anyhow!("a Python channel needs uv on PATH"))?
    } else {
        program_of(&words.program)
    };
    let mut args = words.args.clone();
    if python {
        let mut through_uv = vec![
            "run".to_string(),
            "--no-project".to_string(),
            "python".to_string(),
        ];
        through_uv.append(&mut args);
        args = through_uv;
    }
    #[cfg(windows)]
    if read_only {
        let spawned = crate::restricted::spawn(&program, &args, &words.cwd, &words.env)
            .with_context(|| {
                format!("starting {:?} read-only in {:?}", words.program, words.cwd)
            })?;
        return Ok(Program::restricted(spawned));
    }
    #[cfg(not(windows))]
    if read_only {
        anyhow::bail!("read-only channels require the Windows restricted-token launcher");
    }
    let mut command = Command::new(program);
    command
        .args(&args)
        .current_dir(&words.cwd)
        .envs(words.env.iter().map(|(k, v)| (k.clone(), v.clone())))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Its own process group, so stopping this channel can take the whole tree.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let child = command
        .spawn()
        .map_err(|e| anyhow::anyhow!("starting {:?} in {:?}: {e}", words.program, words.cwd))?;
    Ok(Program::plain(child))
}

/// Runs one channel. `read_only` is a launch flag an older relay refuses, never ignores.
pub fn run(dir: &Path, read_only: bool) -> anyhow::Result<()> {
    let words: Words = serde_json::from_slice(&std::fs::read(dir.join("cmd"))?)?;
    // SPEC's "validate" is the protocol and not the build: a peer's relay is whatever
    // that machine installed.
    if !words.build.is_empty() && words.build != protocol::version_line() {
        eprintln!(
            "gongga-relay: this relay is build {} and the file was written by {}: one shape,              two builds, which is what the protocol check above is for",
            protocol::version_line(),
            words.build
        );
    }
    let mut child = start(&words, read_only)?;
    let pid = child.id();
    // Its streams are pumped into `out` here: Git's bash cannot write to an inherited
    // handle.
    let log = std::sync::Arc::new(std::sync::Mutex::new(append(&dir.join("out"))?));
    let mut pumps = Vec::new();
    if let Some(pipe) = child.take_stdout() {
        let log = std::sync::Arc::clone(&log);
        pumps.push(std::thread::spawn(move || pump(pipe, log)));
    }
    if let Some(pipe) = child.take_stderr() {
        // Kept apart on request: a line of logging between two frames is no frame.
        let log = if words.split_streams {
            std::sync::Arc::new(std::sync::Mutex::new(append(&dir.join("err"))?))
        } else {
            std::sync::Arc::clone(&log)
        };
        pumps.push(std::thread::spawn(move || pump(pipe, log)));
    }
    // Armed so `kill` takes what the program started, not only the program.
    #[cfg(windows)]
    let mut chair = {
        let chair = crate::job::ProcessJob::own_closed();
        if let Some(chair) = &chair {
            chair.assign_handle(child.handle());
        }
        chair
    };
    let started_at = now_millis();
    write_status(
        dir,
        &Status {
            pid,
            started_at,
            exit: None,
            ended_at: None,
        },
    )?;
    // The command file is the server's to create: its first line must not be missed.
    let commands = dir.join("in");
    let mut offset: u64 = 0;
    let mut killed = false;
    loop {
        offset = drain(&commands, offset, &mut child, &mut killed)?;
        if killed {
            #[cfg(windows)]
            if let Some(chair) = &chair {
                // Kill the closed job too: descendants can hold the pipe after
                // child exit, preventing EOF and status.
                chair.terminate();
            }
        }
        if let Some(exit) = ended(&mut child)? {
            // The exit is written after both streams: its last frame is already in the files.
            for pump in pumps {
                let _ = pump.join();
            }
            let status = Status {
                pid,
                started_at,
                exit: Some(exit),
                ended_at: Some(now_millis()),
            };
            write_status(dir, &status)?;
            #[cfg(windows)]
            if let Some(chair) = chair.take() {
                chair.release();
            }
            // What it printed is in `out` already: its own handles wrote it.
            return Ok(());
        }
        std::thread::sleep(POLL);
    }
}

/// The child's status, when it has ended.
fn ended(child: &mut Program) -> anyhow::Result<Option<i32>> {
    Ok(child.try_wait()?)
}

/// Copies one stream into the log for as long as it says anything.
///
/// # Invariant
///
/// Every chunk is flushed as it lands: a reader of `out` is waiting for it, and a
/// channel whose output sat in this process's buffer would look silent.
fn pump<R: Read>(mut pipe: R, log: std::sync::Arc<std::sync::Mutex<std::fs::File>>) {
    let mut buffer = [0u8; 4096];
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
                let _ = log.write_all(&buffer[..read]);
                let _ = log.flush();
            }
            Err(_) => break,
        }
    }
}

/// Applies every command appended to `in` since `offset`.
///
/// # Invariant
///
/// One line, one command: `input <base64>` writes to stdin, `kill` ends the program
/// and, on Windows, every process in its job so descendants cannot hold the streams open.
fn drain(path: &Path, offset: u64, child: &mut Program, killed: &mut bool) -> anyhow::Result<u64> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Ok(offset);
    };
    let length = file.metadata()?.len();
    if length <= offset {
        return Ok(offset);
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut fresh = String::new();
    file.read_to_string(&mut fresh)?;
    // A line still being written is left for the next look.
    let complete = match fresh.rfind('\n') {
        Some(at) => at + 1,
        None => return Ok(offset),
    };
    let (whole, _) = fresh.split_at(complete);
    for line in whole.lines() {
        match line.trim_end() {
            "kill" => {
                child.close_stdin();
                #[cfg(unix)]
                {
                    // The whole group: a program started with `&` is still its child.
                    unsafe {
                        libc::kill(-(child.id() as i32), libc::SIGKILL);
                    }
                }
                // Said, not fatal: the relay is what the channel still has.
                if let Err(e) = child.kill() {
                    eprintln!("gongga-relay: could not end pid {}: {e}", child.id());
                }
                *killed = true;
            }
            other => {
                let Some(encoded) = other.strip_prefix("input ") else {
                    tracing::warn!(file = %path.display(), "`in` said {other:?}, which is no command");
                    continue;
                };
                let Some(bytes) = crate::base64::decode(encoded.trim()) else {
                    tracing::warn!("`in` carried an input that is not base64; it is dropped");
                    continue;
                };
                child.write_stdin(&bytes)?;
            }
        }
    }
    Ok(offset + complete as u64)
}

/// Opens a file for appending, creating it, so two writers interleave and neither
/// truncates.
fn append(path: &Path) -> anyhow::Result<std::fs::File> {
    Ok(std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(true)
        .open(path)?)
}

/// Writes `status` in place, where a reader will find it whole.
///
/// # Invariant
///
/// No rename: a rename needs the delete right on the old name, and the account
/// a home names is writable and not deletable, so the rewrite is the file
/// itself. A read that lands mid-write parses as no JSON -- the brackets do
/// not close -- and the server's reader treats that as "nothing said yet" and
/// looks again, so a torn read heals on the next poll.
fn write_status(dir: &Path, status: &Status) -> anyhow::Result<()> {
    let text = serde_json::to_vec(status)?;
    std::fs::write(dir.join("status"), &text)?;
    Ok(())
}

/// Milliseconds since the epoch, as the rest of this server spells them.
fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis() as i64)
        .unwrap_or(0)
}
