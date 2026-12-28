//! Command shapes the harness refuses before a program runs.
//!
//! # Invariant
//!
//! A recursive delete of a guarded directory, or a `taskkill` `/IM` naming a guarded
//! image, is refused, and nothing else is: a shape the tables do not carry gets
//! through, and a sentence that only mentions one is refused. Each refusal says it is
//! a match and names what the operator can do instead. See
//! `docs/notes/server-destructive.md`.

use std::path::{Path, PathBuf};

use crate::prompts::Prompts;

/// The programs whose recursive form deletes a tree, as each is named, and how that
/// program spells "recursive".
///
/// # Invariant
///
/// One table, read one way. A name this table does not carry is a shape this build
/// does not know, which is what "may be mistaken" means.
const RECURSIVE: &[(&str, Flag, Where)] = &[
    ("rm", Flag::Short("r"), Where::After),
    ("rmdir", Flag::Either, Where::After),
    ("rd", Flag::Either, Where::After),
    ("del", Flag::Slash('s'), Where::After),
    ("erase", Flag::Slash('s'), Where::After),
    ("remove-item", Flag::Powershell("recurse"), Where::After),
    ("ri", Flag::Powershell("recurse"), Where::After),
    ("find", Flag::Literal("-delete"), Where::BeforeSwitches),
];

/// The image stems a `taskkill` `/IM` may not name: this harness's own processes.
///
/// # Invariant
///
/// One stem is every running copy of that program on the machine, across windows and
/// servers this session does not own. A kill by pid never enters this list.
const GUARDED_IMAGES: &[&str] = &[
    "gongga-tui",
    "gongga-client",
    "gongga-server",
    "gongga-relay",
];

/// Where a program's own paths stand in its words.
#[derive(Debug, Clone, Copy)]
enum Where {
    /// Every word after the program: `rm -rf ~`.
    After,
    /// The words before the program's first switch: `find ~ -name x -delete`.
    BeforeSwitches,
}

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
    /// The switch itself is the delete: find's `-delete`.
    Literal(&'static str),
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
            // `-r` alone prefixes both `-Recurse` and `-ReadOnly`.
            Flag::Powershell(name) => {
                lower.len() > 2 && lower.starts_with('-') && name.starts_with(&lower[1..])
            }
            Flag::Literal(name) => lower == *name,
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

/// What a call is refused with, when a program's words match a guarded shape.
///
/// # Invariant
///
/// The one door all call sites use: `exec` starting a program and `input_channel`
/// writing to one are the same question, asked with the same tables.
pub fn refuses(prompts: &Prompts, home: &Path, cwd: Option<&Path>, words: &str) -> Option<String> {
    if let Some(command) = matched(words, cwd, &guarded(home)) {
        return Some(refusal(prompts, &command));
    }
    image_kill(words).map(|command| {
        crate::prompts::harness_wrap(prompts.render(
            crate::prompts::IMAGE_KILL_REFUSAL,
            &[("command", command.as_str())],
        ))
    })
}

/// The `taskkill` segment that names a guarded image through `/IM`, when there is one.
///
/// # Invariant
///
/// `/im` is matched after leading `/` or `-` are stripped, so cmd's `/IM` and Git
/// Bash's `//IM` are one flag. The token right after it is the image; `/F` or its
/// absence changes nothing, because closing a window stops its server too.
fn image_kill(words: &str) -> Option<String> {
    let tokens = tokenize(words);
    let mut index = 0;
    while index < tokens.len() {
        if !names(&tokens[index], "taskkill") {
            index += 1;
            continue;
        }
        let end = segment_end(&tokens, index + 1);
        let said = &tokens[index + 1..end];
        let kills_guarded = (0..said.len()).any(|at| {
            is_image_flag(&said[at])
                && said
                    .get(at + 1)
                    .is_some_and(|image| image_names_guarded(image))
        });
        if kills_guarded {
            return Some(segment_text("taskkill", said));
        }
        index = end;
    }
    None
}

/// Whether this token is `taskkill`'s `/IM` switch.
fn is_image_flag(token: &str) -> bool {
    token
        .trim_start_matches(['/', '-'])
        .eq_ignore_ascii_case("im")
}

/// Whether an `/IM` operand names or globs onto one of `GUARDED_IMAGES`.
///
/// # Invariant
///
/// Case and `.exe` are dropped from the operand's last path component before `*` is
/// read. The four stems are fixed, so the match is constant work per operand.
fn image_names_guarded(image: &str) -> bool {
    let base = image.rsplit(['/', '\\']).next().unwrap_or(image);
    let lower = base.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    GUARDED_IMAGES
        .iter()
        .any(|guarded| wildcard_holds(stem, guarded))
}

/// Whether `pattern` (where only `*` is special) covers `text`.
///
/// # Invariant
///
/// Only `*` is a wildcard; other bytes compare exactly. The last `*` seen retries one
/// byte further, and the loop condition bounds every read on both slices.
fn wildcard_holds(pattern: &str, text: &str) -> bool {
    let (bytes, text) = (pattern.as_bytes(), text.as_bytes());
    let (mut at, mut offset, mut star, mut retry) = (0, 0, None, 0);
    while offset < text.len() {
        if at < bytes.len() && bytes[at] != b'*' && bytes[at] == text[offset] {
            at += 1;
            offset += 1;
        } else if at < bytes.len() && bytes[at] == b'*' {
            star = Some(at);
            at += 1;
            retry = offset;
        } else if let Some(star_at) = star {
            at = star_at + 1;
            retry += 1;
            offset = retry;
        } else {
            return false;
        }
    }
    while at < bytes.len() && bytes[at] == b'*' {
        at += 1;
    }
    at == bytes.len()
}

/// A segment's words rejoined for the refusal's `{{command}}`.
fn segment_text(program: &str, said: &[String]) -> String {
    let mut command = program.to_string();
    for token in said {
        command.push(' ');
        command.push_str(token);
    }
    command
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
            .find(|(name, _, _)| names(&tokens[index], name));
        let Some((program, flag, window)) = table else {
            index += 1;
            continue;
        };
        let end = segment_end(&tokens, index + 1);
        let said = &tokens[index + 1..end];
        let operands = match window {
            Where::After => said,
            Where::BeforeSwitches => {
                let cut = said
                    .iter()
                    .position(|token| token.starts_with('-'))
                    .unwrap_or(said.len());
                &said[..cut]
            }
        };
        if flag.holds_on(said) && operands.iter().any(|token| reaches(token, cwd, guarded)) {
            return Some(segment_text(program, said));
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
            // A quoted run is words inside a word: `cmd /c "rd /s /q %USERPROFILE%"`.
            Some(close) if character == close => {
                quoted = None;
                tokens.extend(tokenize(&std::mem::take(&mut current)));
            }
            Some(_) => current.push(character),
            None if character == '\'' || character == '"' => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
                quoted = Some(character);
            }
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
    let Some(whole) = placed(&expand(token), cwd, guarded) else {
        return false;
    };
    let asked = components(&whole);
    guarded.iter().any(|directory| {
        let directory = components(directory);
        if directory.is_empty() || asked.is_empty() {
            return false;
        }
        // The directory itself, or one above it; a bare glob is any one name.
        let shared = asked.len().min(directory.len());
        let above = asked.len() <= directory.len()
            && (0..shared).all(|at| covers(&asked[at], &directory[at]));
        // Everything inside it: one bare glob below, `~/*` and `~/*.*`.
        let inside = asked.len() == directory.len() + 1
            && (0..directory.len()).all(|at| asked[at] == directory[at])
            && is_glob(&asked[directory.len()]);
        above || inside
    })
}

/// Whether a word of the command accounts for one word of the directory.
fn covers(asked: &str, held: &str) -> bool {
    asked == held || is_glob(asked)
}

/// Whether a word is nothing but glob: `*`, `.*`, `*.*`.
fn is_glob(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|character| character == '*' || character == '.')
}

/// A token as this machine spells a path: Git Bash hands out `/c/Users`, and a
/// Windows program reads `C:/Users`.
///
/// # Invariant
///
/// A leading `/` is a root, never a switch: `/c/x` is `C:/x`, `/cygdrive/c/x` is the
/// same, and any other root takes the drive of a guarded directory, because that is
/// the volume the comparison can be about. A relative path is placed against `cwd`,
/// and `None` says the caller cannot place it.
fn placed(text: &str, cwd: Option<&Path>, guarded: &[PathBuf]) -> Option<PathBuf> {
    let text = text.replace('\\', "/");
    if let Some(rest) = text.strip_prefix('/') {
        let rest = rest.strip_prefix("cygdrive/").unwrap_or(rest);
        let bytes = rest.as_bytes();
        if bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b'/' {
            return Some(PathBuf::from(format!("{}:/{}", &rest[..1], &rest[2..])));
        }
        let drive = guarded.iter().find_map(|directory| drive_of(directory))?;
        return Some(PathBuf::from(format!("{drive}:/{rest}")));
    }
    let path = PathBuf::from(&text);
    match path.is_absolute() {
        true => Some(path),
        false => cwd.map(|cwd| cwd.join(path)),
    }
}

/// The drive a guarded directory sits on, as `C`, when it states one.
fn drive_of(directory: &Path) -> Option<String> {
    let text = directory.to_string_lossy();
    let mut characters = text.chars();
    match (characters.next(), characters.next()) {
        (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => {
            Some(letter.to_ascii_uppercase().to_string())
        }
        _ => None,
    }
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
        // `$NAME` runs to the end of the name; `%NAME%` and `${NAME}` have a
        // closing character of their own.
        let end = match braced || character == '%' {
            true => characters[start..]
                .iter()
                .position(|c| *c == closing)
                .map(|offset| start + offset),
            false => characters[start..]
                .iter()
                .position(|c| !c.is_alphanumeric() && *c != '_' && *c != ':')
                .map(|offset| start + offset)
                .or(Some(characters.len())),
        };
        let Some(end) = end.filter(|end| *end > start) else {
            expanded.push(character);
            index += 1;
            continue;
        };
        let name: String = characters[start..end].iter().collect();
        // PowerShell's `$env:NAME` is the same NAME under another sigil.
        let name = name
            .split_once(':')
            .filter(|(head, _)| head.eq_ignore_ascii_case("env"))
            .map(|(_, tail)| tail.to_string())
            .unwrap_or(name);
        match std::env::var(&name) {
            Ok(value) => expanded.push_str(&value),
            Err(_) => expanded.extend(&characters[index..=end]),
        }
        index = end + 1;
    }
    expanded
}

/// A path as the components a comparison can hold: no `.`, `..` folded, one case.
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
