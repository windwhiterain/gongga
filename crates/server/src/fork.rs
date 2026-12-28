//! One checkout, kept as official plus personal.
//!
//! See `docs/notes/server-fork.md`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The branch a repository publishes on.
pub const OFFICIAL: &str = "main";

/// The machine's own edits. No upstream: it moves only by rebase.
pub const PERSONAL: &str = "local";

/// What one refresh did, for the line it writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sync {
    /// There was nothing here; a clone was made from this URL.
    Cloned(String),
    /// The checkout moved to a newer commit.
    Fetched,
    /// Already at what the remote offers, and the personal branch is on top.
    Current,
    /// The directory exists and is not a clone: left exactly as it is.
    Foreign,
    /// A personal branch conflicts with upstream: the rebase was undone and the branch kept.
    Conflicted,
}

/// A repository the machine reads and sometimes edits.
#[derive(Debug, Clone)]
pub struct Fork {
    dir: PathBuf,
}

impl Fork {
    pub fn at(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    /// Where the checkout is.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether there is a clone here at all: a repository whose config is its own.
    ///
    /// # Invariant
    ///
    /// `owned`, so neither an emptied `.git` nor a worktree of somebody else's
    /// repository counts: both would have `git` read and write a config this module
    /// does not own -- inside a project worktree that renamed the project's own
    /// `origin` to the content's. See `docs/notes/server-fork.md`.
    pub fn exists(&self) -> bool {
        owned(&self.dir).is_some()
    }

    /// Clones it when it is absent, and leaves anything else alone.
    ///
    /// # Invariant
    ///
    /// A directory this module did not clone is never written to: the roots it
    /// serves are read by the server and owned by whoever put them there.
    pub fn ensure(&self, urls: &[String]) -> anyhow::Result<Sync> {
        if self.exists() {
            return Ok(Sync::Current);
        }
        if present(&self.dir) {
            return Ok(Sync::Foreign);
        }
        self.clone(urls)
    }

    /// Makes the checkout match its remote, keeping the personal branch on top.
    ///
    /// # Invariant
    ///
    /// A silent network is not a refusal: a machine with no route to the repository
    /// keeps what it has, and the caller decides what an unreadable root means for it.
    /// A mirror holding commits of its own is one, because every read below is from it.
    pub fn sync(&self) -> anyhow::Result<Sync> {
        self.fetch()?;
        self.advance()
    }

    /// Fetches the remote without moving the local branches or the working tree.
    ///
    /// # Invariant
    ///
    /// `sync` (the community clone) adopts the fetch at once; `ship::update`
    /// inspects the fetched tip's protocol first and adopts the newest commit that
    /// speaks this build's protocol. Nothing here writes a local branch or the worktree.
    pub fn fetch(&self) -> anyhow::Result<()> {
        if !self.exists() {
            anyhow::bail!("{} is not a clone", self.dir.display());
        }
        // Not `pull`: the personal branch has no upstream to pull from.
        git_ok(&self.dir, &["fetch", "-q", "origin"])
    }

    /// Moves the official branch to the fetched remote's, then rebases the
    /// personal branch on top.
    pub fn advance(&self) -> anyhow::Result<Sync> {
        let before = self.head();
        let official = self.fast_forward_official()?;
        let rebased = self.rebase_personal(&official);
        if let Some(official) = official
            && let Rebasing::Conflicted(why) = &rebased
        {
            // An error, not a warning: the checkout stays where it is, and every later
            // start reads that content in git's own words.
            tracing::error!(
                fork = %self.dir.display(),
                "the personal branch was not rebased: {why}; the commits to rebase are \
                 in `git -C {} log --oneline {official}..{PERSONAL}`",
                self.dir.display()
            );
        }
        Ok(match rebased {
            Rebasing::Conflicted(_) => Sync::Conflicted,
            _ if before == self.head() => Sync::Current,
            _ => Sync::Fetched,
        })
    }

    /// The fetched official tip, read without moving a local branch; `ship::update` inspects it first.
    pub fn remote_official(&self) -> Option<String> {
        let out = git(
            &self.dir,
            &[
                "rev-parse",
                "--verify",
                "-q",
                &format!("refs/remotes/origin/{OFFICIAL}"),
            ],
        );
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .filter(|text| !text.is_empty())
    }

    /// The commit this checkout's content is: the personal branch when there is
    /// one, and the official branch otherwise.
    pub fn content(&self) -> Option<String> {
        self.branch_commit(PERSONAL)
            .or_else(|| self.branch_commit(OFFICIAL))
            .or_else(|| self.head())
    }

    /// The commit the official branch is at here, after a fetch.
    pub fn official(&self) -> Option<String> {
        self.branch_commit(OFFICIAL)
    }

    /// Refuses a mirror that has taken commits of its own.
    ///
    /// # Invariant
    ///
    /// Counted against the remote-tracking ref, not a fetch: a commit of the mirror's
    /// own is there whether or not this start has reached the network, and
    /// `origin/main..main` is exactly those. A mirror merely *behind* is silent -- that
    /// is what a fast-forward is for -- so the two failures stay distinguishable.
    pub fn refuse_ahead(&self) -> anyhow::Result<()> {
        let remote = format!("refs/remotes/origin/{OFFICIAL}");
        if !git(&self.dir, &["rev-parse", "--verify", "-q", &remote])
            .status
            .success()
        {
            return Ok(());
        }
        let out = git(
            &self.dir,
            &["rev-list", "--count", &format!("{remote}..{OFFICIAL}")],
        );
        if !out.status.success() {
            return Ok(());
        }
        let ahead = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if ahead == "0" || ahead.is_empty() {
            return Ok(());
        }
        anyhow::bail!(
            "{}: `{OFFICIAL}` is {ahead} commit(s) ahead of `origin/{OFFICIAL}`, so it is \
             no longer a mirror; it feeds every read below it -- `git -C {} reset --hard \
             origin/{OFFICIAL}` returns it",
            self.dir.display(),
            self.dir.display(),
        )
    }

    /// The commit a branch names, if that branch exists.
    pub fn branch_commit(&self, name: &str) -> Option<String> {
        let out = git(
            &self.dir,
            &["rev-parse", "--verify", "-q", &format!("refs/heads/{name}")],
        );
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// The branch checked out, or `None` when HEAD is detached.
    pub fn branch(&self) -> Option<String> {
        let out = git(&self.dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
        if !out.status.success() {
            return None;
        }
        let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!name.is_empty()).then_some(name)
    }

    /// The commit this checkout is on.
    pub fn head(&self) -> Option<String> {
        let out = git(&self.dir, &["rev-parse", "HEAD"]);
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// One file as a commit has it, which is how content that is not checked out is
    /// read.
    pub fn blob(&self, commit: &str, path: &str) -> Option<Vec<u8>> {
        let out = git(&self.dir, &["show", &format!("{commit}:{path}")]);
        out.status.success().then_some(out.stdout)
    }

    /// The first URL that clones, or why none of them did.
    fn clone(&self, urls: &[String]) -> anyhow::Result<Sync> {
        if let Some(parent) = self.dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut last = "no clone URL was configured".to_string();
        for url in urls {
            let out = Command::new(program())
                .args(["clone", "-q"])
                .arg(url)
                .arg(&self.dir)
                .output()?;
            if out.status.success() {
                return Ok(Sync::Cloned(url.clone()));
            }
            last = format!("{url}: {}", String::from_utf8_lossy(&out.stderr).trim());
            // A half-made tree makes the next URL refuse to clone into it.
            let _ = std::fs::remove_dir_all(&self.dir);
        }
        anyhow::bail!("cannot clone {} ({last})", self.dir.display())
    }

    /// Moves the official branch to the remote's, out of the worktree's way.
    ///
    /// # Invariant
    ///
    /// A mirror that has taken commits of its own is a refusal, not a stale branch. It
    /// feeds every read below it, so leaving it behind serves content nobody published
    /// while looking like a working home -- the failure only shows as content that
    /// "did not arrive", with every publish check passing.
    fn fast_forward_official(&self) -> anyhow::Result<Option<String>> {
        let remote = format!("refs/remotes/origin/{OFFICIAL}");
        if !git(&self.dir, &["rev-parse", "--verify", "-q", &remote])
            .status
            .success()
        {
            return Ok(None);
        }
        if self.branch().as_deref() == Some(OFFICIAL) {
            // A checked-out branch cannot be moved by a refspec.
            let out = git(&self.dir, &["merge", "--ff-only", "-q", &remote]);
            if !out.status.success() {
                return Err(self.refuse_mirror(&out));
            }
        } else {
            let spec = format!("{remote}:refs/heads/{OFFICIAL}");
            // This checkout by path, not `.`: the process's directory is no longer its.
            let source = self.dir.to_string_lossy().to_string();
            let out = git(&self.dir, &["fetch", "-q", &source, &spec]);
            if !out.status.success() {
                return Err(self.refuse_mirror(&out));
            }
        }
        Ok(self.official())
    }

    /// Moves the official branch to a commit the fetched history holds, with the tree.
    ///
    /// # Invariant
    ///
    /// The target is a commit of the fetched official history -- an ancestor of the
    /// remote tip -- so the branch stays a mirror and takes none of its own. A
    /// checked-out branch cannot be moved under its worktree: the tree is detached at
    /// the commit first, which refuses when work in it would have to go, and the
    /// branch is checked out again after the ref moved.
    pub fn align_official(&self, commit: &str) -> anyhow::Result<()> {
        if self.branch_commit(OFFICIAL).as_deref() == Some(commit) {
            return Ok(());
        }
        let checked_out = self.branch().as_deref() == Some(OFFICIAL);
        if checked_out {
            let out = git(&self.dir, &["checkout", "-q", "--detach", commit]);
            if !out.status.success() {
                anyhow::bail!(
                    "the checkout {} cannot be moved to {commit}: {}",
                    self.dir.display(),
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
        }
        git_ok(
            &self.dir,
            &["update-ref", &format!("refs/heads/{OFFICIAL}"), commit],
        )?;
        if checked_out {
            let out = git(&self.dir, &["checkout", "-q", OFFICIAL]);
            if !out.status.success() {
                anyhow::bail!(
                    "the checkout {} was reset to {commit}, and checking out {OFFICIAL} again \
                     failed: {}",
                    self.dir.display(),
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
        }
        Ok(())
    }

    /// The error a mirror that took commits of its own is refused with.
    ///
    /// # Invariant
    ///
    /// The command that clears it is in the message: the branch is a mirror, so the
    /// answer is `reset --hard` to the remote, and a home's own commits belong on
    /// `local`, where every refresh rebases them onto this branch.
    fn refuse_mirror(&self, out: &Output) -> anyhow::Error {
        anyhow::anyhow!(
            "{}: `{OFFICIAL}` has commits the remote does not, so it cannot fast-forward \
             ({}); it is a mirror and takes none of its own -- `git -C {} reset --hard \
             origin/{OFFICIAL}` returns it",
            self.dir.display(),
            String::from_utf8_lossy(&out.stderr).trim(),
            self.dir.display(),
        )
    }

    /// Puts the personal branch back on top of `base`.
    ///
    /// # Invariant
    ///
    /// A conflict is undone, not left behind: a half-finished rebase would block the
    /// next refresh and confuse anyone typing `git status`. The branch keeps the
    /// commits it had, the conflict is reported, and the next refresh tries again --
    /// a person resolves it when they are ready, never the server.
    fn rebase_personal(&self, base: &Option<String>) -> Rebasing {
        let Some(base) = base else {
            return Rebasing::Settled;
        };
        if self.branch_commit(PERSONAL).is_none() {
            return Rebasing::Settled;
        }
        // Rebasing moves the worktree: only when that branch is the one out.
        if self.branch().as_deref() != Some(PERSONAL) {
            return Rebasing::Settled;
        }
        if git(&self.dir, &["merge-base", "--is-ancestor", base, PERSONAL])
            .status
            .success()
        {
            return Rebasing::Settled;
        }
        // No `--autostash`: a checkout holding work is the reader's, and the refusal is
        // reported with git's own words.
        let rebase = git(&self.dir, &["rebase", "-q", base]);
        if rebase.status.success() {
            return Rebasing::Rebased;
        }
        let why = String::from_utf8_lossy(&rebase.stderr)
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("git said nothing")
            .trim()
            .to_string();
        let _ = git(&self.dir, &["rebase", "--abort"]);
        Rebasing::Conflicted(why)
    }
}

/// What happened to the personal branch.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Rebasing {
    /// Nothing to do: no personal branch, or it is already on top.
    Settled,
    /// Moved onto the official branch.
    Rebased,
    /// Refused, and undone: git's first line of complaint, in git's own words.
    Conflicted(String),
}

/// Whether anything at all is at `dir`.
fn present(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

/// `git` by name: it is what the machine has, and a path resolved at build time is
/// wrong on the next one.
pub fn program() -> &'static str {
    "git"
}

/// Git bounded by silence, not duration: silence is what hangs a start.
pub fn bounded() -> Command {
    let mut cmd = Command::new(program());
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env(
            "GIT_SSH_COMMAND",
            format!("{} -o BatchMode=yes -o ConnectTimeout=10", ssh()),
        )
        .args([
            "-c",
            "http.lowSpeedLimit=1000",
            "-c",
            "http.lowSpeedTime=20",
        ]);
    cmd
}

/// OpenSSH, which a `git@` clone URL goes through.
fn ssh() -> &'static str {
    "ssh"
}

/// Whether two spellings name one directory, as the file system has it.
///
/// # Invariant
///
/// Resolved, not compared as text: git prints forward slashes and either case, and
/// one directory has one identity. A path that does not resolve is not one we own.
fn same_path(told: &Path, dir: &Path) -> bool {
    match (std::fs::canonicalize(told), std::fs::canonicalize(dir)) {
        (Ok(told), Ok(dir)) => told == dir,
        _ => false,
    }
}

/// `git` with both of its directories named, so nothing is searched for.
///
/// # Invariant
///
/// `--git-dir` and `--work-tree` are the whole context: `git -C` lets git answer for
/// the repository a path sits *inside*, which is how a test home inside a worktree
/// had this project's `origin` renamed. A git directory that is not readable runs
/// nothing and fails in git's own words. See `docs/notes/server-fork.md`.
///
/// # Invariant
///
/// No argument may be a path for git to resolve against "here", `.` included: the
/// process's directory is not the checkout's, so a relative path names the wrong tree.
pub fn git_at(git_dir: &Path, work_tree: Option<&Path>, args: &[&str]) -> std::process::Output {
    try_git_at(git_dir, work_tree, args).unwrap_or_else(|e| panic!("running git {args:?}: {e}"))
}

/// The same, for a caller that has an answer for a git that will not start.
///
/// # Invariant
///
/// One construction, two ways to answer it: the arguments a checkout is read through
/// are written once, so no caller can name a different pair of directories.
pub fn try_git_at(
    git_dir: &Path,
    work_tree: Option<&Path>,
    args: &[&str],
) -> std::io::Result<std::process::Output> {
    let mut cmd = bounded();
    cmd.arg(format!("--git-dir={}", git_dir.display()));
    if let Some(work_tree) = work_tree {
        cmd.arg(format!("--work-tree={}", work_tree.display()));
    }
    cmd.args(args).output()
}

/// `git` in a checkout this module owns, which is the only shape it will run in.
///
/// # Invariant
///
/// A directory that is not `owned` gets `<dir>/.git` named instead: git then refuses
/// (that path is missing, empty, or a worktree pointer, never a repository) and the
/// caller's own refusal -- "is not a clone" -- is what a person reads.
pub fn git(dir: &Path, args: &[&str]) -> std::process::Output {
    let named = owned(dir).unwrap_or_else(|| dir.join(".git"));
    git_at(&named, Some(dir), args)
}

/// The git directory a checkout's own `.git` names, read rather than discovered.
///
/// # Invariant
///
/// Read, not found: a `.git` directory is itself, a `.git` file names one (resolved
/// against the checkout), and anything else is nothing at all. Resolving a pointer is
/// not a search upward -- the pointer is this directory's own statement.
pub fn git_dir(dir: &Path) -> Option<PathBuf> {
    let entry = dir.join(".git");
    if std::fs::metadata(&entry).ok()?.is_dir() {
        return Some(entry);
    }
    let text = std::fs::read_to_string(&entry).ok()?;
    let named = text
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))?
        .trim();
    let named = dir.join(named);
    named.is_dir().then_some(named)
}

/// The git directory of a checkout whose config is its own, if this path is one.
///
/// # Invariant
///
/// Ownership is the *common* directory: a plain clone names `<dir>/.git` itself,
/// while a worktree names the repository it belongs to, and a submodule names its
/// superproject's. Config written through either of those is somebody else's, so they
/// are not checkouts this module may touch.
fn owned(dir: &Path) -> Option<PathBuf> {
    let git = git_dir(dir)?;
    same_path(&common_dir(&git)?, &dir.join(".git")).then_some(git)
}

/// The directory a repository registers its worktrees in, as git names it.
///
/// # Invariant
///
/// Git's own answer, resolved against the git directory that was asked: a relative
/// answer names a path inside that directory, never one inside the process's.
pub fn common_dir(git: &Path) -> Option<PathBuf> {
    let out = try_git_at(git, None, &["rev-parse", "--git-common-dir"]).ok()?;
    if !out.status.success() {
        return None;
    }
    let told = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Some(match Path::new(&told).is_absolute() {
        true => PathBuf::from(told),
        false => git.join(told),
    })
}

/// The same, as an error when git refused.
pub fn git_ok(dir: &Path, args: &[&str]) -> anyhow::Result<()> {
    let out = git(dir, args);
    anyhow::ensure!(
        out.status.success(),
        "git {} in {}: {}",
        args.join(" "),
        dir.display(),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(())
}
