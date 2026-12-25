//! What a skill is on disk, and where a session reads one.
//!
//! See `docs/notes/skill-lib.md`.

use std::path::{Path, PathBuf};

pub mod package;

pub use package::{Package, is_package, package_of, request, request_at, schema_of, schema_text};

/// The file that makes a directory a skill, and the one a reader opens.
const SKILL: &str = "SKILL.md";

/// Which root a skill came from, in the words a reader already knows.
///
/// # Invariant
///
/// `ALL` is the precedence order, and it is the same one the server expands
/// `@skill(...)` with and the command layer completes against: a name in more than one
/// layer is the first one read, so a session's own import beats the checkout's, which
/// beats the home's, which beats the machine's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bucket {
    /// A skill this session imported by `import_skill`: a row it holds, not a root
    /// on disk, and visible to this session only.
    Session,
    /// The checkout the session works in.
    Project,
    /// This harness's own content, installed under its home by the pin.
    Harness,
    /// The machine's, which is the community clone linked into `~/.agents/skills`.
    General,
}

impl Bucket {
    /// Every bucket, most specific first: the order a name is resolved in.
    pub const ALL: [Bucket; 4] = [
        Bucket::Session,
        Bucket::Project,
        Bucket::Harness,
        Bucket::General,
    ];

    /// The word a table's `bucket` column says, and the one a prompt already uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Bucket::Session => "session",
            Bucket::Project => "project",
            Bucket::Harness => "harness",
            Bucket::General => "general",
        }
    }
}

/// The three directories a session may take a skill from, each one holding
/// skill directories rather than being one.
#[derive(Debug, Clone)]
pub struct Roots {
    /// `<cwd>/.agents/skills`; `None` when that checkout is another machine's.
    pub project: Option<PathBuf>,
    /// `<home>/ship/skills`, the content checkout's own skill directories.
    pub home: PathBuf,
    /// `~/.agents/skills`; `None` when this machine cannot say where home is.
    pub machine: Option<PathBuf>,
}

impl Roots {
    /// The roots of one session: its own directory, its home, its machine.
    pub fn new(project: Option<PathBuf>, home: PathBuf, machine: Option<PathBuf>) -> Self {
        Self {
            project,
            home,
            machine,
        }
    }

    /// Where `bucket` keeps its skills, when that layer is on this disk.
    ///
    /// # Invariant
    ///
    /// The session layer is no directory: its skills are the rows a session holds,
    /// resolved by the server's walk, so an instance reading these roots never sees
    /// one session's imports.
    fn dir(&self, bucket: Bucket) -> Option<&Path> {
        match bucket {
            Bucket::Session => None,
            Bucket::Project => self.project.as_deref(),
            Bucket::Harness => Some(&self.home),
            Bucket::General => self.machine.as_deref(),
        }
    }

    /// Every skill installed, in precedence order.
    ///
    /// # Invariant
    ///
    /// A skill is a directory that holds a `SKILL.md`, at any depth under a root: a skill
    /// may keep a sub-skill inside its own directory (`subagent/config`), and a name is
    /// the path from the root when the header names none. Each root walks in sorted
    /// order, so a table drawn twice is the same table.
    pub fn all(&self) -> Vec<Skill> {
        let mut all = Vec::new();
        for bucket in Bucket::ALL {
            let Some(root) = self.dir(bucket) else {
                continue;
            };
            let mut found = Vec::new();
            walk(root, root, &mut found);
            found.sort();
            all.extend(found.iter().map(|(dir, name)| declared(bucket, dir, name)));
        }
        all
    }

    /// Every skill a name opens, most specific first: the first is the one that runs.
    pub fn named(&self, name: &str) -> Vec<Skill> {
        self.all()
            .into_iter()
            .filter(|skill| skill.name == name)
            .collect()
    }

    /// The skill one name opens: the nearer layer's, the row every caller takes.
    ///
    /// # Invariant
    ///
    /// The name is the whole address, and [`Bucket::ALL`] is its precedence.
    /// A layer is a field of the row, so a spelling that carries one names no skill.
    /// Nothing here reads a path: a root is one directory of skills, and how deep a
    /// layer keeps its own files is not part of what a caller says.
    ///
    /// See `docs/notes/skill-lib.md`.
    pub fn find(&self, name: &str) -> Option<Skill> {
        self.named(name).into_iter().next()
    }
}

/// One skill directory: what its frontmatter declares, and where its files are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    /// What `@skill(...)` names it by: the frontmatter's, or the directory's.
    pub name: String,
    /// The one line saying what it is for; empty when the file declares none.
    pub description: String,
    /// The `SKILL.md` itself, which is what a reader opens.
    pub path: PathBuf,
    pub bucket: Bucket,
}

impl Skill {
    /// The directory the skill's files live in: where `package.rs` finds its package.
    pub fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }
}

/// Reads one skill directory's frontmatter, falling back to its path from the root.
fn declared(bucket: Bucket, dir: &Path, relative: &str) -> Skill {
    let path = dir.join(SKILL);
    let meta = frontmatter_text(&std::fs::read_to_string(&path).unwrap_or_default());
    Skill {
        name: meta
            .name
            .unwrap_or_else(|| relative.trim_end_matches('/').to_string()),
        description: meta.description,
        path,
        bucket,
    }
}

/// Every directory under a root that holds a `SKILL.md`, with the path that names it.
///
/// # Invariant
///
/// A symbolic link is a skill's whole directory, not a place to look inside: the
/// machine's skills are links into its own clone, and a walk that followed them would
/// read one skill twice and a loop forever.
fn walk(root: &Path, at: &Path, out: &mut Vec<(PathBuf, String)>) {
    let Ok(entries) = std::fs::read_dir(at) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|dir| dir.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        if dir.join(SKILL).is_file() {
            let relative = dir
                .strip_prefix(root)
                .unwrap_or(&dir)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((dir.clone(), relative));
        }
        if std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_symlink()) {
            continue;
        }
        walk(root, &dir, out);
    }
}

/// The name and description a `SKILL.md` declares, read from its text.
///
/// # Invariant
///
/// One parse, whoever holds the bytes: a skill read on a peer is this function's answer
/// too, so the body a peer's project layer carries is declared the way this machine's
/// is. `dir` is the skill's directory, spelled for the machine it is on, and names it
/// when the header does not.
pub fn declared_of(text: &str, dir: &str) -> (String, String) {
    let meta = frontmatter_text(text);
    let name = meta.name.unwrap_or_else(|| {
        dir.trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_string()
    });
    (name, meta.description)
}

/// What the header block declares: the two fields the index needs.
#[derive(Debug, Default)]
struct Meta {
    name: Option<String>,
    description: String,
}

/// `---`, then top-level `key: value` lines, then `---`.
///
/// # Invariant
///
/// Only top-level keys are read, and only these two: an indented line belongs to the key
/// above it (`metadata:` and its fields), which is the reader's or another harness's, not
/// this function's.
/// The same header block.
fn frontmatter_text(text: &str) -> Meta {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return Meta::default();
    }
    let mut meta = Meta::default();
    for line in lines.by_ref().take_while(|line| line.trim() != "---") {
        if line.len() != line.trim_start().len() {
            continue;
        }
        let Some((key, value)) = line.trim().split_once(':') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        match key.trim() {
            "name" if !value.is_empty() => meta.name = Some(value.to_string()),
            "description" => meta.description = value.to_string(),
            _ => {}
        }
    }
    meta
}

/// A path the way a POSIX shell reads it: `C:\a\b` is `/c/a/b`, and a POSIX path is itself.
pub fn shell_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(drive), Some(':')) if drive.is_ascii_alphabetic() => {
            format!("/{}{}", drive.to_ascii_lowercase(), &text[2..])
        }
        _ => text,
    }
}
