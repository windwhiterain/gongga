//! The one command shape the harness refuses: a recursive delete of the home.
//!
//! # Invariant
//!
//! This is a match on words, not a wall, and it is written down as one: a program
//! that spells its delete another way gets through, and a sentence that only mentions
//! one is refused. The account that used to be the wall is gone -- an account that may
//! write but not delete cannot commit a cache, so every tool that cleans up after
//! itself failed under it -- and what is left is the guess this module makes. The
//! refusal says so, and the operator is the one who can do the deletion.
//!
//! # What is watched
//!
//! Two homes are guarded, and the shape refused is a *recursive* delete of either or
//! of any directory above it: the profile this server's user lives in, and the home
//! this server serves. A directory above them is the worse case, so it is the same
//! answer -- `rm -rf ~`, `rm -rf "$HOME"`, `rm -rf /c/Users`, `rd /s /q %USERPROFILE%`,
//! `Remove-Item -Recurse -Force $env:USERPROFILE`. A delete that is not recursive is
//! not matched: a file is a file.
//!
//! # Where it is read
//!
//! The words a channel's program is started with, and every line a call writes into
//! it, because those are the two moments a program is told what to do. A path a match
//! cannot place -- a relative one written into a running channel, whose own directory
//! this module does not know -- is not judged: a guess that cannot place it has
//! nothing to say. See `docs/notes/server-destructive.md`.

use std::path::{Path, PathBuf};

use crate::prompts::Prompts;

/// The programs whose recursive form deletes a tree, as each is named, and how that
/// program spells "recursive".
///
/// # Invariant
///
/// One table, read one way. A name this table does not carry is a shape this build
/// does not know, which is what "may be mistaken" means.
const RECURSIVE: &[(&str, Flag)] = &[
    ("rm", Flag::Short("r")),
    ("rmdir", Flag::Either),
    ("rd", Flag::Either),
    ("del", Flag::Slash('s')),
    ("erase", Flag::Slash('s')),
    ("remove-item", Flag::Powershell("recurse")),
    ("ri", Flag::Powershell("recurse")),
];

/// How a program spells "recursive".
#[derive(Debug, Clone, Copy)]
enum Flag {
    /// `-r`, `-rf`, `-R`, `--recursive`: a short cluster carrying the letter.
    Short(&'static str),
    /// A short cluster carrying the letter, or cmd's own `/s`.
    Either,
    /// cmd's own spelling.
    Slash(char),
    /// PowerShell's `-Recurse`, which any unambiguous prefix of names.
    Powershell(&'static str),
}

impl Flag {
    /// Whether this token is the recursive flag, read the way the program reads it.
    fn holds(self, token: &str) -> bool {
        let lower = token.to_ascii_lowercase();
        match self {
            Flag::Short(letter) => {
                lower == "--recursive"
                    || (lower.starts_with('-')
                        && !lower.starts_with("--")
                        && lower.contains(letter))
            }
            Flag::Either => {
                lower == "/s" || lower == "--recursive" || Flag::Short("r").holds(token)
            }
            Flag::Slash(letter) => lower == format!("/{letter}"),
            // `-r` alone is a prefix of both `-Recurse` and `-ReadOnly`, so the
            // shortest unambiguous spelling is what a match accepts.
            Flag::Powershell(name) => {
                lower.len() > 2 && lower.starts_with('-') && name.starts_with(&lower[1..])
            }
        }
    }

    /// Whether this program is being told to work recursively, anywhere in its words.
    fn holds_on(self, operands: &[String]) -> bool {
        operands.iter().any(|token| self.holds(token))
    }
}

/// What a call is refused with, when a program is about to delete the home.
///
/// # Invariant
///
/// The words are the content's: a home that rewords its prose says what it refuses in
/// its own.
pub fn refusal(prompts: &Prompts, command: &str) -> String {
    crate::prompts::harness_wrap(
        prompts.render(crate::prompts::HOME_DELETE_REFUSAL, &[("command", command)]),
    )
}

/// What a call is refused with, when the words it is about to give a program are a
/// recursive delete of the home.
///
/// # Invariant
///
/// The one door both call sites use: `exec` starting a program and `input_channel`
/// writing to one are the same question, asked with the same table and the same two
/// guarded directories.
pub fn refuses(prompts: &Prompts, home: &Path, cwd: Option<&Path>, words: &str) -> Option<String> {
    matched(words, cwd, &guarded(home)).map(|command| refusal(prompts, &command))
}

/// The guarded directories: the profile this server's user lives in, and the home
/// this server serves.
///
/// # Invariant
///
/// The profile is the environment's, because that is what `~` means to the program
/// this judges; the home is the caller's, because a home may sit anywhere. A machine
/// that states no profile leaves the home as the one guarded directory.
pub fn guarded(home: &Path) -> Vec<PathBuf> {
    let mut guarded = Vec::with_capacity(2);
    if let Some(profile) = profile() {
        guarded.push(profile);
    }
    guarded.push(home.to_path_buf());
    guarded
}

/// Where this server's user lives, as the environment states it.
fn profile() -> Option<PathBuf> {
    ["USERPROFILE", "HOME"]
        .iter()
        .find_map(|name| std::env::var_os(name).map(PathBuf::from))
}

/// The command that would delete a guarded directory, when this text holds one.
///
/// # Invariant
///
/// One tokenizer, one table, one comparison: `cwd` places a relative path (and `None`
/// says the caller cannot, which is not a refusal), and every token after a program is
/// read both as a flag and as a path, so `rm -rf ~` and `rm ~ -rf` are one command
/// here.
pub fn matched(words: &str, cwd: Option<&Path>, guarded: &[PathBuf]) -> Option<String> {
    let tokens = tokenize(words);
    let mut index = 0;
    while index < tokens.len() {
        let table = RECURSIVE
            .iter()
            .find(|(name, _)| names(&tokens[index], name));
        let Some((program, flag)) = table else {
            index += 1;
            continue;
        };
        let end = segment_end(&tokens, index + 1);
        let operands = &tokens[index + 1..end];
        if flag.holds_on(operands) && operands.iter().any(|token| reaches(token, cwd, guarded)) {
            let mut command = (*program).to_string();
            for token in operands {
                command.push(' ');
                command.push_str(token);
            }
            return Some(command);
        }
        index = end;
    }
    None
}

/// Whether this token is a program named `name`: its last component, without the
/// native extension, matched exactly.
fn names(token: &str, name: &str) -> bool {
    let stem = token
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(token)
        .to_ascii_lowercase();
    let stem = stem.strip_suffix(".exe").unwrap_or(&stem);
    stem == name
}

/// The index just past the tokens of this segment.
///
/// # Invariant
///
/// A segment ends where a shell would start another command, and `tokenize` keeps the
/// boundary as a token of its own, so a boundary is what this stops at.
fn segment_end(tokens: &[String], from: usize) -> usize {
    let mut index = from;
    while index < tokens.len() && !is_boundary(&tokens[index]) {
        index += 1;
    }
    index
}

/// The words of a command line, with a segment boundary kept as a token of its own.
///
/// # Invariant
///
/// A quoted run is one word, so a path with a space in it is a path; a boundary is a
/// word of its own, so `a && rm -rf ~` is two segments and the program is found in the
/// second.
fn tokenize(words: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quoted: Option<char> = None;
    for character in words.chars() {
        match quoted {
            Some(close) if character == close => quoted = None,
            Some(_) => current.push(character),
            None if character == '\'' || character == '"' => quoted = Some(character),
            None if character.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            None if boundary_char(character) => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
                let boundary = character.to_string();
                if tokens.last() != Some(&boundary) {
                    tokens.push(boundary);
                }
            }
            None => current.push(character),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Whether this character starts another command, whatever word it was written in.
fn boundary_char(character: char) -> bool {
    matches!(character, ';' | '|' | '&' | '(' | ')')
}

/// Whether this token is a segment boundary rather than a word of a command.
///
/// # Invariant
///
/// A boundary token is one boundary character and nothing else, which is what
/// `tokenize` pushes, so the two readers cannot disagree.
fn is_boundary(token: &str) -> bool {
    let mut characters = token.chars();
    matches!(characters.next(), Some(character) if boundary_char(character))
        && characters.next().is_none()
}

/// Whether a token names a guarded directory or a directory above one.
///
/// # Invariant
///
/// The token is expanded the way the shell would expand it -- `~`, `$NAME`, `${NAME}`,
/// `%NAME%` -- and then compared component by component, without touching the disk:
/// the directory may be one the command has already deleted, so asking the filesystem
/// what a path *is* would answer nothing about what the command says.
fn reaches(token: &str, cwd: Option<&Path>, guarded: &[PathBuf]) -> bool {
    if is_flag(token) {
        return false;
    }
    let expanded = PathBuf::from(expand(token));
    let whole = match expanded.is_absolute() {
        true => expanded,
        false => match cwd {
            Some(cwd) => cwd.join(&expanded),
            None => return false,
        },
    };
    let asked = components(&whole);
    guarded.iter().any(|directory| {
        let directory = components(directory);
        !directory.is_empty()
            && directory.len() >= asked.len()
            && directory[..asked.len()] == asked[..]
    })
}

/// Whether this token is a program's switch rather than a path it works on.
fn is_flag(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    match lower.starts_with('/') {
        // `/s` is cmd's; `/usr/bin` and `/c/Users` are paths.
        true => lower.len() == 2 && lower.as_bytes()[1].is_ascii_alphabetic(),
        false => lower.starts_with('-'),
    }
}

/// A token with the shell's own home and variable references written out.
///
/// # Invariant
///
/// One expansion for every spelling: `~` at the front is the profile, and a name
/// between `$`, `${}` or `%` is the environment's value. A name the environment does
/// not state is left as it was written, which reaches nothing.
fn expand(token: &str) -> String {
    let mut expanded = String::with_capacity(token.len());
    let mut rest = token;
    if let Some(tail) = rest.strip_prefix('~')
        && (tail.is_empty() || tail.starts_with(['/', '\\']))
        && let Some(profile) = profile()
    {
        expanded.push_str(&profile.to_string_lossy());
        rest = tail;
    }
    let characters: Vec<char> = rest.chars().collect();
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if character != '$' && character != '%' {
            expanded.push(character);
            index += 1;
            continue;
        }
        let braced = character == '$' && characters.get(index + 1) == Some(&'{');
        let start = index + if braced { 2 } else { 1 };
        let closing = if braced { '}' } else { character };
        let end = characters[start..]
            .iter()
            .position(|c| *c == closing)
            .map(|offset| start + offset);
        let Some(end) = end.filter(|end| *end > start) else {
            expanded.push(character);
            index += 1;
            continue;
        };
        let name: String = characters[start..end].iter().collect();
        match std::env::var(&name) {
            Ok(value) => expanded.push_str(&value),
            Err(_) => expanded.extend(&characters[index..=end]),
        }
        index = end + 1;
    }
    expanded
}

/// A path as the components a comparison can hold: native separators, no `.`, `..`
/// folded, and every component in one case.
fn components(path: &Path) -> Vec<String> {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut parts: Vec<String> = Vec::new();
    for part in text.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other.to_ascii_lowercase()),
        }
    }
    parts
}
