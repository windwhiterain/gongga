//! One path space: the machine a session's paths live on, and what it reads and runs.
//!
//! See `docs/notes/server-space.md`.

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use crate::remote::Endpoint;
use crate::remote::protocol::{Event, Stream};
use crate::remote::transport::{DirEntry, EndpointFile, Runner};

/// A path's machine, as a caller stated it, and the path in that machine's spelling.
///
/// # Invariant
///
/// One reader of the `remote://` spelling, and one writer of it ([`landed`]): a caller
/// that resolved a path and a caller that reports one cannot disagree about where a file
/// is. `None` is a path that names no machine, so the caller's own answer stands;
/// `Some(None)` is `remote://local/` -- this machine, stated; `Some(Some(name))` is a
/// peer. See `docs/notes/server-space.md`.
pub type Named<'a> = Option<(Option<&'a str>, &'a str)>;

/// The one `remote://` prefix every door shares.
pub const PREFIX: &str = "remote://";

/// The one reader of the `remote://` spelling.
///
/// # Invariant
///
/// The prefix counts only when it is whole: `remote://`, a name, then `/`. A peer's tail
/// must be absolute in its own spelling, because the only directory here is this machine's.
/// See `docs/notes/server-space.md`.
pub fn machine_of(path: &str) -> Named<'_> {
    let rest = match path.strip_prefix(PREFIX) {
        Some(rest) => rest,
        None => return None,
    };
    let (name, tail) = match rest.split_once('/') {
        Some(pair) => pair,
        None => return None,
    };
    if name.is_empty() || is_local_name(name) {
        return Some((None, tail));
    }
    Some((Some(name), tail))
}

/// Whether a stated name is this machine under another name.
///
/// # Invariant
///
/// The empty name, `local` and `none` are the three spellings SPEC gives this machine.
/// Nothing else is: a name this machine does not configure is a refusal, never a quiet
/// fall back to here.
pub fn is_local_name(name: &str) -> bool {
    let name = name.trim();
    name.is_empty()
        || name.eq_ignore_ascii_case(protocol::local_machine())
        || name.eq_ignore_ascii_case("none")
}

/// One path with forward slashes, the one separator a `remote://` spelling uses.
///
/// # Invariant
///
/// A path this platform built (`\`-joined, or `\\?\`-prefixed) and a peer's own are one
/// text here: SPEC spells a whole path `C:/x`, so the same file has one spelling
/// whoever wrote it.
fn slashed(path: &str) -> String {
    path.strip_prefix(r"\\?\")
        .unwrap_or(path)
        .replace('\\', "/")
}

/// A path as the machine that holds it spells it, the machine stated.
///
/// # Invariant
///
/// [`machine_of`] reads back exactly what this writes, and this machine is
/// `remote://local/`, never one of its names, or one file would be two references.
/// The separator belongs to every arm: the reader splits at the first `/`, so a name run
/// into the path reads as a machine no table configures with a relative tail.
/// A stored row keeps it; [`shown`] is what a session reads.
pub fn landed(machine: Option<&str>, path: &str) -> String {
    let name = machine.unwrap_or(protocol::local_machine());
    format!("{PREFIX}{name}/{}", slashed(path))
}

/// A path as the session reading it spells it.
///
/// # Invariant
///
/// One writer for a path this harness puts into session text: the reading session's
/// space decides. A file this machine holds is bare for a session standing here and
/// `remote://local/...` for one standing on a peer, where a bare path would be read
/// there; a peer's path names the peer either way. The tail is [`slashed`], so one file
/// has one spelling. See `docs/notes/server-space.md`.
pub fn shown(reader: &Space, holder: Option<&str>, path: &str) -> String {
    match (holder, reader.name()) {
        (Some(name), _) => landed(Some(name), path),
        (None, None) => slashed(path),
        (None, Some(_)) => landed(None, path),
    }
}

/// A path a caller stated, once the machine it names is checked.
///
/// # Invariant
///
/// The `remote://` spelling names a machine *and* a whole path, so a prefixed path has to
/// be absolute: a relative one would be resolved against a directory on this machine and
/// then sent to another one. A relative path is spelled without the prefix, where the
/// caller's own directory stands. See `docs/notes/server-space.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stated<'a> {
    /// No prefix: the caller's own machine stands.
    Unstated(&'a str),
    /// `remote://local/…`: this machine, stated.
    Here(&'a str),
    /// `remote://<name>/…`: that peer, and the path in its spelling.
    There(&'a str, &'a str),
}

impl<'a> Stated<'a> {
    /// The path itself, without the machine's prefix, when one was stated.
    pub fn tail(&self) -> &'a str {
        match self {
            Stated::Unstated(tail) | Stated::Here(tail) => tail,
            Stated::There(_, tail) => tail,
        }
    }

    /// The directory it states, or `None` when it names a machine and no directory.
    ///
    /// # Invariant
    ///
    /// An empty tail is the machine's own starting directory, reported by the machine:
    /// the caller has no directory to hand to it, and inventing `.` would be a statement
    /// about where that machine keeps things.
    pub fn directory(&self) -> Option<&'a str> {
        match self.tail() {
            "" => None,
            whole => Some(whole),
        }
    }

    /// The peer it names, when it names one.
    pub fn peer(&self) -> Option<&'a str> {
        match self {
            Stated::There(name, _) => Some(name),
            _ => None,
        }
    }
}

/// Reads a stated path, and refuses a prefixed one that is not whole.
///
/// # Invariant
///
/// `remote://<name>/` -- the name and nothing after it -- names the machine and states no
/// directory, which is what a session placed on a peer means before its shell reports
/// one. It is the one prefixed spelling whose tail is allowed to be empty; every other
/// one has to be absolute. See `docs/notes/server-space.md`.
pub fn stated(path: &str) -> Result<Stated<'_>, String> {
    let Some((named, tail)) = machine_of(path) else {
        // A path that merely begins with those letters is a path that begins with them.
        return Ok(Stated::Unstated(path));
    };
    if tail.is_empty() {
        return Ok(match named {
            Some(name) => Stated::There(name, ""),
            None => Stated::Here(""),
        });
    }
    if !is_whole(tail) {
        let hint = spelled_whole(path)
            .map(|spelled| format!(" Did you mean `{spelled}`?"))
            .unwrap_or_default();
        return Err(match named {
            Some(name) => format!(
                "{tail:?} is relative, and a `remote://` path names a machine and a whole path: \
                 `remote://{name}/{tail}` would be looked for under a directory on this machine \
                 and then sent to {name:?}.{hint} Spell it as {name:?} spells it ({}), \
                 or state a bare relative path to mean this session's own directory.",
                absolute_spelling()
            ),
            None => format!(
                "{tail:?} is relative, and a `remote://` path names a machine and a whole path: \
                 `{PREFIX}{}/{tail}` would be looked for under a directory on this machine.{hint} \
                 Spell it as this machine spells it ({}), or state a bare relative path \
                 to mean this session's own directory.",
                protocol::local_machine(),
                absolute_spelling()
            ),
        });
    }
    Ok(match named {
        Some(name) => Stated::There(name, tail),
        None => Stated::Here(tail),
    })
}

/// Whether a path is whole in a machine's spelling: `/` on a POSIX peer, or a drive.
///
/// # Invariant
///
/// Both spellings are accepted because a peer's platform is the peer's fact: a Windows
/// peer's `/c:/…` and a POSIX peer's `/home/…` are the same shape here, and only the
/// machine that holds the path can say more.
pub(crate) fn is_whole(path: &str) -> bool {
    let path = path.replace('\\', "/");
    path.starts_with('/')
        || path
            .char_indices()
            .nth(1)
            .is_some_and(|(at, c)| at == 1 && c == ':' && path.as_bytes()[0].is_ascii_alphabetic())
}

/// What a whole path looks like, for a refusal's own words.
fn absolute_spelling() -> &'static str {
    "`/home/you/x`, `C:/Users/you/x`, or `//` for the root of a peer's filesystem"
}

/// The same `remote://` spelling with the separator doubled, so its relative tail is whole.
///
/// # Invariant
///
/// The machine name the caller wrote stays the machine named and only the separator is
/// doubled: nothing of this machine's directory is joined to a peer's tail. A text with
/// no machine and separator has no suggestion. See `docs/notes/server-space.md`.
fn spelled_whole(path: &str) -> Option<String> {
    let rest = path.strip_prefix(PREFIX)?;
    let (name, tail) = rest.split_once('/')?;
    let name = match name.trim() {
        "" => protocol::local_machine(),
        name => name,
    };
    Some(format!("{PREFIX}{name}//{tail}"))
}

/// What one program printed, and what it exited with, on one path space.
///
/// # Invariant
///
/// The exit status is the program's own: `None` is a peer that ended without saying, or
/// a connection that died first -- never a guess of `0`, which a caller would read as
/// "it worked".
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Run {
    pub exit: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Run {
    /// Whether it ran to its end and said it succeeded.
    pub fn succeeded(&self) -> bool {
        self.exit == Some(0)
    }

    /// Its standard output as text, for a program that prints text.
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

/// Where a session's paths live: this machine, or the peer they are on.
///
/// # Invariant
///
/// One value decides both, so no caller asks which machine it is on: a path handed to
/// [`Space::run`] is resolved by the machine that owns it, and a program is started
/// there. A peer is reached through one connection that is kept, so a message naming
/// twelve files costs one dial rather than twelve. See `docs/notes/server-space.md`.
#[derive(Clone)]
pub struct Space {
    endpoint: Endpoint,
    /// The name this machine's operator gave the peer, when these paths are a peer's.
    ///
    /// # Invariant
    ///
    /// Kept here because it is the one thing a path this space holds is spelled with
    /// (`remote://<name>/…`), and no caller of a read can supply it: the space that read
    /// the file is the only thing that knows which machine's file it was. See
    /// `docs/notes/server-space.md`.
    name: Option<String>,
    /// The kept connection, when there is one; dropped and re-dialled when it dies.
    link: std::sync::Arc<Mutex<Option<Runner>>>,
}

impl std::fmt::Debug for Space {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Space")
            .field("endpoint", &self.endpoint.describe())
            .finish()
    }
}

impl Space {
    /// This machine, named no way at all.
    pub fn local() -> Self {
        Self {
            endpoint: Endpoint::local(std::path::PathBuf::new()),
            name: None,
            link: std::sync::Arc::new(Mutex::new(None)),
        }
    }

    /// The space of one endpoint: its own machine when it is this one, else the peer
    /// the operator calls `name`.
    pub fn of(endpoint: Endpoint, name: Option<&str>) -> Self {
        let name = name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .filter(|_| endpoint.is_remote())
            .map(str::to_string);
        Self {
            endpoint,
            name,
            link: std::sync::Arc::new(Mutex::new(None)),
        }
    }

    /// The operator's name for this machine, and `None` when it is this one.
    ///
    /// # Invariant
    ///
    /// This machine is `None` and never a name, so `remote://local/` is the one spelling
    /// of a path here: a space that took the operator's word for this machine would make
    /// the same file two references. See `docs/notes/server-space.md`.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Whether the paths here are this machine's.
    pub fn is_local(&self) -> bool {
        !self.endpoint.is_remote()
    }

    /// What a caller is told it ran on.
    pub fn describe(&self) -> String {
        self.endpoint.describe()
    }

    /// Which of a session's two machines these paths are on.
    pub fn machine(&self) -> crate::session::Machine {
        match self.is_local() {
            true => crate::session::Machine::Local,
            false => crate::session::Machine::Remote,
        }
    }

    /// The one path `named` means here, relative ones joined against `cwd`.
    ///
    /// # Invariant
    ///
    /// A peer's path is joined the way its own shell joins it, not this platform's:
    /// `\` becomes `/`, a drive letter reads as absolute, and a relative name hangs off
    /// the directory the caller stated rather than wherever this process stands.
    pub fn spell(&self, cwd: &Path, named: &str) -> String {
        match self.is_local() {
            true => crate::multimodal::resolve(cwd, named)
                .to_string_lossy()
                .into_owned(),
            false => {
                let named = named.replace('\\', "/");
                let absolute = named.starts_with('/')
                    || named.char_indices().nth(1).is_some_and(|(at, c)| {
                        c == ':' && named.as_bytes()[0].is_ascii_alphabetic() && at == 1
                    });
                let home = cwd.to_string_lossy();
                if absolute || home.is_empty() {
                    return named;
                }
                format!("{}/{}", home.trim_end_matches('/'), named)
            }
        }
    }

    /// The whole of one file here, by the spelling [`Space::spell`] gave it.
    ///
    /// # Invariant
    ///
    /// A missing file is `None` rather than an error: every caller of this is resolving
    /// a reference, and a reference nothing can be read for stays literal in the text
    /// instead of failing what named it.
    pub async fn read_bytes(&self, path: &str) -> Option<Vec<u8>> {
        match self.is_local() {
            true => std::fs::read(path).ok(),
            false => {
                let mut bytes = Vec::new();
                let mut offset = 0u64;
                loop {
                    let chunk = self.link().await.ok()?.read(path, offset).await.ok()?;
                    bytes.extend_from_slice(&chunk.data);
                    if chunk.eof || chunk.data.is_empty() {
                        return Some(bytes);
                    }
                    // Every chunk moves the cursor: a runner that stopped advancing it
                    // would be read for ever.
                    if chunk.next <= offset {
                        return None;
                    }
                    offset = chunk.next;
                }
            }
        }
    }

    /// At most `max_bytes` from one file, without reading the rest into memory.
    ///
    /// # Invariant
    ///
    /// The same missing-file rule as [`Self::read_bytes`] holds: an unreadable path is
    /// `None`. A peer is read only until the prefix is full, so a huge file cannot turn
    /// reference expansion into a whole-file transfer.
    pub async fn read_bytes_up_to(&self, path: &str, max_bytes: usize) -> Option<Vec<u8>> {
        match self.is_local() {
            true => {
                use std::io::Read;
                let file = std::fs::File::open(path).ok()?;
                let mut bytes = Vec::new();
                file.take(max_bytes as u64).read_to_end(&mut bytes).ok()?;
                Some(bytes)
            }
            false => {
                let mut bytes = Vec::new();
                let mut offset = 0u64;
                while bytes.len() < max_bytes {
                    let chunk = self.link().await.ok()?.read(path, offset).await.ok()?;
                    let take = chunk.data.len().min(max_bytes - bytes.len());
                    bytes.extend_from_slice(&chunk.data[..take]);
                    if chunk.eof || chunk.data.is_empty() {
                        break;
                    }
                    if chunk.next <= offset {
                        return None;
                    }
                    offset = chunk.next;
                }
                Some(bytes)
            }
        }
    }

    /// One existing-sized file chunk and the offset after it.
    ///
    /// # Invariant
    ///
    /// `next` is strictly past `offset` unless `eof` is true, so a caller reading until
    /// `eof` never spins on a peer that stopped advancing. A regular file's size is
    /// never a caller-supplied budget.
    pub async fn read_chunk(
        &self,
        path: &str,
        offset: u64,
    ) -> anyhow::Result<(Vec<u8>, u64, bool)> {
        if self.is_local() {
            use tokio::io::{AsyncReadExt, AsyncSeekExt};
            let mut file = tokio::fs::File::open(path).await?;
            file.seek(std::io::SeekFrom::Start(offset)).await?;
            let size = crate::remote::runner::READ_CHUNK;
            let mut buffer = vec![0u8; size];
            let mut filled = 0;
            while filled < size {
                match file.read(&mut buffer[filled..]).await? {
                    0 => break,
                    read => filled += read,
                }
            }
            buffer.truncate(filled);
            return Ok((buffer, offset + filled as u64, filled < size));
        }
        let chunk = self.link().await?.read(path, offset).await?;
        let eof = chunk.eof || chunk.data.is_empty();
        if !eof && chunk.next <= offset {
            anyhow::bail!("the endpoint's file chunk did not advance its offset");
        }
        Ok((chunk.data, chunk.next, eof))
    }

    /// The names in one directory here, and the directory that was read, both by a
    /// spelling [`Space::spell`] gave the path.
    ///
    /// # Invariant
    ///
    /// An empty `path` is this machine's starting directory; the second half is always
    /// the directory really read, so a caller inserting an entry never has to join it
    /// onto the nothing it sent.
    pub async fn list(&self, path: &str) -> Option<(String, Vec<DirEntry>)> {
        match self.is_local() {
            true => {
                let root = match path.trim() {
                    "" => std::env::current_dir().ok()?,
                    given => std::path::PathBuf::from(given),
                };
                let root = std::fs::canonicalize(&root).unwrap_or(root);
                let mut entries: Vec<DirEntry> = std::fs::read_dir(&root)
                    .ok()?
                    .flatten()
                    .map(|entry| {
                        let kind = entry.file_type().ok();
                        // A link to a directory is listed as one: the community bucket
                        // is junctions, and a skipped junction hides its skills.
                        let linked_dir =
                            kind.is_some_and(|kind| kind.is_symlink()) && entry.path().is_dir();
                        DirEntry {
                            name: entry.file_name().to_string_lossy().into_owned(),
                            is_dir: linked_dir || kind.is_some_and(|kind| kind.is_dir()),
                            is_file: kind.is_some_and(|kind| kind.is_file()),
                        }
                    })
                    .collect();
                entries.sort_by(|a, b| a.name.cmp(&b.name));
                let read = crate::session::stated(&root);
                Some((read, entries))
            }
            false => self.link().await.ok()?.list(path).await.ok(),
        }
    }

    /// The room left on this machine's volume, seen from one path here.
    ///
    /// # Invariant
    ///
    /// Asked through the same kept connection a reference is read on: a disk report
    /// after a tool call must not cost a dial of its own.
    pub async fn free_space(&self, path: &str) -> Option<u64> {
        match self.is_local() {
            true => crate::disk::free_space(std::path::Path::new(path)),
            false => self.link().await.ok()?.space(path).await.ok().flatten(),
        }
    }

    /// What this machine says is at one path, or nothing when it cannot be asked.
    pub async fn stat(&self, path: &str) -> Option<EndpointFile> {
        match self.is_local() {
            true => {
                // Read where it really is: `.` is a directory but not a whole path,
                // and a caller inserting an entry joins it onto one.
                let given = std::path::Path::new(path);
                let meta = std::fs::metadata(given).ok()?;
                Some(EndpointFile {
                    path: crate::session::stated(given),
                    exists: true,
                    is_file: meta.is_file(),
                    is_dir: meta.is_dir(),
                    size: meta.len(),
                })
            }
            false => self.link().await.ok()?.stat(path).await.ok(),
        }
    }

    /// Whether the machine that owns `path` answers that it is a directory still there.
    ///
    /// # Invariant
    ///
    /// The answer is three-valued because two different "no"s must not merge:
    /// `Ok(false)` is the owning machine saying the directory is gone, while `Err` is the
    /// machine itself not answering (a dead peer). A caller that skips cleanup for a
    /// deleted directory must keep refusing when the peer cannot be asked: that refusal
    /// is what leaves a session whole while its worktree may still exist.
    pub async fn directory_exists(&self, path: &Path) -> Result<bool, String> {
        match self.is_local() {
            true => Ok(std::fs::metadata(path).is_ok_and(|meta| meta.is_dir())),
            false => {
                let runner = self.link().await.map_err(|e| e.to_string())?;
                let file = runner
                    .stat(&path.to_string_lossy())
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(file.exists && file.is_dir)
            }
        }
    }

    /// The peer's own home, as its greeting spelled it with forward slashes.
    ///
    /// # Invariant
    ///
    /// Only a peer has one here: this machine's home is not the place a peer's
    /// skill runtime may be written, and a peer that did not name its home refuses.
    pub(crate) async fn home(&self) -> anyhow::Result<String> {
        if self.is_local() {
            anyhow::bail!("the local space has no peer home");
        }
        let runner = self.link().await?;
        runner
            .home()
            .ok_or_else(|| anyhow::anyhow!("the endpoint's runner did not name its home directory"))
    }

    /// The peer's `uv`, which the runner finds or fetches on that machine.
    ///
    /// # Invariant
    ///
    /// The answer is a path the peer can start, never one resolved on this machine.
    pub(crate) async fn uv(&self) -> anyhow::Result<String> {
        if self.is_local() {
            anyhow::bail!("the local space uses this machine's own interpreter");
        }
        self.link().await?.uv().await
    }

    /// Writes one whole file here atomically, creating its parents.
    ///
    /// # Invariant
    ///
    /// A reader sees the old file or the whole new one, never half: a temporary
    /// beside the target is appended and then moved over it by the owning machine.
    /// The remote route uses the same `Append` + `mv` shape as `gongga_space.py`.
    pub async fn write_bytes(
        &self,
        path: &str,
        bytes: &[u8],
        timeout: Option<Duration>,
    ) -> anyhow::Result<()> {
        if self.is_local() {
            let target = Path::new(path);
            let parent = match target.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent,
                _ => Path::new("."),
            };
            std::fs::create_dir_all(parent)?;
            let temporary = parent.join(format!(".gongga-{}", uuid::Uuid::new_v4()));
            std::fs::write(&temporary, bytes)?;
            if let Err(error) = std::fs::rename(&temporary, target) {
                let _ = std::fs::remove_file(&temporary);
                return Err(error.into());
            }
            return Ok(());
        }
        let runner = self.link().await?;
        let slash = path.rfind(['/', '\\']);
        let parent = match slash {
            Some(0) => "/",
            Some(at) => &path[..at],
            None => ".",
        };
        let parent = parent.trim_end_matches(['/', '\\']);
        let parent = if parent.is_empty() { "/" } else { parent };
        let temporary = format!("{parent}/.gongga-{}", uuid::Uuid::new_v4());
        const APPEND_CHUNK: usize = 256 * 1024;
        let staged = async {
            if bytes.is_empty() {
                runner.append(&temporary, &[]).await?;
            } else {
                for chunk in bytes.chunks(APPEND_CHUNK) {
                    runner.append(&temporary, chunk).await?;
                }
            }
            Ok::<(), anyhow::Error>(())
        }
        .await;
        if let Err(error) = staged {
            let _ = self.remove_remote(&temporary, timeout).await;
            return Err(error);
        }
        let snippet = concat!(
            "set -e\n",
            "temp=\"$1\"; target=\"$2\"\n",
            "trap 'rm -f \"$temp\"' EXIT\n",
            "if [ -e \"$target\" ]; then chmod --reference=\"$target\" \"$temp\" 2>/dev/null || true; fi\n",
            "mv -f \"$temp\" \"$target\"\n",
            "trap - EXIT\n",
        );
        let args = vec![
            "-c".to_string(),
            snippet.to_string(),
            "gongga-write".to_string(),
            temporary.clone(),
            path.to_string(),
        ];
        match self
            .run_remote(Path::new(""), "bash", &args, None, &[], timeout)
            .await
        {
            Ok(run) if run.succeeded() => Ok(()),
            Ok(run) => {
                let _ = self.remove_remote(&temporary, timeout).await;
                let detail = String::from_utf8_lossy(&run.stderr).trim().to_string();
                Err(anyhow::anyhow!(
                    "could not write {path} on {}: {}",
                    self.describe(),
                    if detail.is_empty() {
                        "the move failed".to_string()
                    } else {
                        detail
                    }
                ))
            }
            Err(error) => {
                let _ = self.remove_remote(&temporary, timeout).await;
                Err(anyhow::anyhow!(
                    "could not write {path} on {}: {error}",
                    self.describe()
                ))
            }
        }
    }

    async fn remove_remote(&self, path: &str, timeout: Option<Duration>) -> Result<(), String> {
        let args = vec![
            "-c".to_string(),
            "rm -f \"$1\"".to_string(),
            "gongga-rm".to_string(),
            path.to_string(),
        ];
        self.run_remote(Path::new(""), "bash", &args, None, &[], timeout)
            .await
            .map(|_| ())
    }

    /// Runs one program to its end, standing in `cwd`, and answers what it printed.
    ///
    /// # Invariant
    ///
    /// `cwd` and `program` are spelled for the machine that owns them: a path this
    /// machine can open is not evidence about a peer's, and a program name is resolved
    /// by that machine's own `PATH`. No clock here: a caller with a deadline wraps this
    /// call in one, because only it knows what its command is worth waiting for.
    pub async fn run(
        &self,
        cwd: &Path,
        program: &str,
        args: &[String],
        stdin: Option<Vec<u8>>,
    ) -> Result<Run, String> {
        match self.is_local() {
            true => run_here(cwd, program, args, stdin).await,
            false => {
                self.run_there_with(cwd, program, args, stdin, &[], None)
                    .await
            }
        }
    }

    /// Runs one program on the peer with extra variables and an optional deadline.
    ///
    /// # Invariant
    ///
    /// The environment is the variables supplied here only in addition to the peer's
    /// own; a remote skill passes its contract facts, never this machine's home or
    /// credentials. A deadline ends the peer shell by closing it, so a timed-out
    /// program is not left writing nowhere.
    pub(crate) async fn run_remote(
        &self,
        cwd: &Path,
        program: &str,
        args: &[String],
        stdin: Option<Vec<u8>>,
        env: &[(String, String)],
        timeout: Option<Duration>,
    ) -> Result<Run, String> {
        if self.is_local() {
            return Err(
                "run_remote is for a peer space; the local space uses its own runner".to_string(),
            );
        }
        self.run_there_with(cwd, program, args, stdin, env, timeout)
            .await
    }

    /// One program on the peer, through the connection this space keeps.
    async fn run_there_with(
        &self,
        cwd: &Path,
        program: &str,
        args: &[String],
        stdin: Option<Vec<u8>>,
        env: &[(String, String)],
        timeout: Option<Duration>,
    ) -> Result<Run, String> {
        let runner = self.link().await.map_err(|e| e.to_string())?;
        // The directory is passed, never resolved here: it is a path as that machine
        // spells it.
        let at = cwd.to_string_lossy().into_owned();
        let asked = (!at.trim().is_empty()).then_some(at.as_str());
        let mut shell = runner
            .open_with(asked, Some(program), Some(args), env)
            .await
            .map_err(|e| e.to_string())?;
        if let Some(bytes) = stdin {
            shell.write(&bytes).await.map_err(|e| e.to_string())?;
        }
        let mut run = Run::default();
        let collect = async {
            while let Some(event) = shell.next_event().await {
                match event {
                    Event::Out { stream, data, .. } => {
                        let Some(bytes) = crate::base64::decode(&data) else {
                            continue;
                        };
                        match stream {
                            Stream::Stdout => run.stdout.extend_from_slice(&bytes),
                            Stream::Stderr => run.stderr.extend_from_slice(&bytes),
                        }
                    }
                    // Its pipes ended: this is the status the peer could prove.
                    Event::End { code, .. } => {
                        run.exit = code;
                        break;
                    }
                    Event::Hello { .. } => continue,
                    Event::HttpRequest { .. } => continue,
                }
            }
        };
        match timeout {
            Some(limit) => match tokio::time::timeout(limit, collect).await {
                Ok(()) => {
                    // The shell is this connection's, so it is given back before the connection goes.
                    let _ = shell.close().await;
                    Ok(run)
                }
                Err(_) => {
                    let _ = shell.close().await;
                    Err(format!(
                        "{program} on {} did not finish within {}s and was stopped; it printed:\n{}{}",
                        self.describe(),
                        limit.as_secs(),
                        String::from_utf8_lossy(&run.stdout),
                        String::from_utf8_lossy(&run.stderr)
                    ))
                }
            },
            None => {
                collect.await;
                let _ = shell.close().await;
                Ok(run)
            }
        }
    }

    /// The peer-side loopback HTTP door this space's runner opened for its connection.
    ///
    /// # Invariant
    ///
    /// Only a peer has one: this machine's programs use `GONGGA_HTTP` from their own
    /// session environment, and a peer door is the peer's own spelling of its loopback.
    pub(crate) async fn http_door(&self) -> anyhow::Result<crate::remote::protocol::HttpDoor> {
        if self.is_local() {
            anyhow::bail!("this machine has no peer HTTP door");
        }
        let runner = self.link().await?;
        runner
            .http_door()
            .ok_or_else(|| anyhow::anyhow!("the peer's runner named no HTTP door"))
    }

    /// The kept connection, dialled if there is none or the old one has died.
    ///
    /// # Invariant
    ///
    /// A dead connection costs one re-dial for the whole read, never a failed read a
    /// caller would have to know to retry: the file a message names may be the first
    /// thing asked after a stall. See `docs/notes/server-space.md`.
    async fn link(&self) -> anyhow::Result<Runner> {
        let held = {
            let mut held = self.link.lock().unwrap_or_else(|e| e.into_inner());
            match held.as_ref().filter(|runner| runner.connected()) {
                Some(runner) => return Ok(runner.clone()),
                None => held.take(),
            }
        };
        drop(held);
        // One chooser for every runner: `pick` speaks this protocol, and places the
        // payload where a peer has none.
        let fresh = crate::remote::pick::runner(&self.endpoint, self.endpoint.answer_timeout())
            .await
            .map_err(|e| anyhow::anyhow!("{}: {e}", self.describe()))?;
        *self.link.lock().unwrap_or_else(|e| e.into_inner()) = Some(fresh.clone());
        Ok(fresh)
    }
}

/// One program on this machine: no protocol, because there is nobody to speak to.
async fn run_here(
    cwd: &Path,
    program: &str,
    args: &[String],
    stdin: Option<Vec<u8>>,
) -> Result<Run, String> {
    use tokio::io::AsyncWriteExt;
    let mut command = tokio::process::Command::new(program);
    if !cwd.as_os_str().is_empty() {
        command.current_dir(cwd);
    }
    command
        .args(args)
        .stdin(match stdin.is_some() {
            true => std::process::Stdio::piped(),
            false => std::process::Stdio::null(),
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start {program}: {e}"))?;
    // Dropped here, so a program reading its standard input sees the end of it.
    if let Some(bytes) = stdin
        && let Some(mut pipe) = child.stdin.take()
    {
        pipe.write_all(&bytes)
            .await
            .map_err(|e| format!("could not write to {program}: {e}"))?;
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(|e| format!("waiting for {program}: {e}"))?;
    Ok(Run {
        exit: output.status.code(),
        stdout: output.stdout,
        stderr: output.stderr,
    })
}
