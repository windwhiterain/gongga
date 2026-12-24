//! Writes the catalog's argument types from `SPEC.md`.
//!
//! See `docs/notes/server-commands.md`.
//!
//! # Invariant
//!
//! One declaration: SPEC's `Server Cmd` and `Python Cmd` signatures type every
//! argument, and this writes the table the catalog reads -- a hand copy is what
//! drifted when `cmd` became `cmds` and `cmds` fell back to the string every missed
//! name got. A spelling SPEC does not name is a build error, and so is a catalog
//! argument no declaration covers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The headings whose fenced signatures declare a server command's arguments.
const DECLARING: [&str; 2] = ["Server Cmd", "Python Cmd"];

/// Arguments the catalog adds that no SPEC signature names.
///
/// # Invariant
///
/// SPEC is the declaration of everything it speaks for, so nothing named there is
/// repeated here (a name both declare is a build error), and nothing else is typed
/// anywhere but here.
const UNNAMED: &[(&str, &str)] = &[
    ("alias", "str"),
    ("artifacts", "bool"),
    ("build", "str"),
    ("clean", "bool"),
    ("client", "str"),
    ("enabled", "bool"),
    ("instance", "bool"),
    ("key", "str"),
    ("kind", "str"),
    ("limit", "int"),
    ("mode", "str"),
    ("model", "str"),
    ("must_create", "bool"),
    ("namespace", "str"),
    ("offset", "str"),
    ("owner", "str"),
    ("parameter", "str"),
    ("parts", "str"),
    ("persistant", "bool"),
    ("replay", "bool"),
    ("rev", "int"),
    ("since", "int"),
    ("stamp", "str"),
    ("tool", "str"),
    ("tui", "str"),
    ("until", "str"),
    ("value", "string | number | boolean | array | object"),
    ("verb", "str"),
    ("wait", "int"),
    ("when", "dict[str, any]"),
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let manifest =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let spec = manifest.join("../../SPEC.md");
    println!("cargo:rerun-if-changed={}", spec.display());
    let text = std::fs::read_to_string(&spec)
        .unwrap_or_else(|error| panic!("reading {}: {error}", spec.display()));
    let mut problems = Vec::new();
    let mut table = declared(&spec, &text, &mut problems);
    for (name, kind) in UNNAMED {
        if table.contains_key(*name) {
            problems.push(format!(
                "build.rs: UNNAMED names {name}, which SPEC.md already types"
            ));
            continue;
        }
        if let Err(why) = spell(kind) {
            problems.push(format!("build.rs: UNNAMED {name:?}: {why}"));
            continue;
        }
        table.insert((*name).to_string(), vec![(*kind).to_string()]);
    }
    if !problems.is_empty() {
        panic!(
            "the catalog's argument types are not the ones SPEC declares:\n  {}",
            problems.join("\n  ")
        );
    }
    let commands = manifest.join("src/commands.rs");
    println!("cargo:rerun-if-changed={}", commands.display());
    let source = std::fs::read_to_string(&commands)
        .unwrap_or_else(|error| panic!("reading {}: {error}", commands.display()));
    let stray: Vec<String> = catalog_args(&source)
        .into_iter()
        .filter(|name| !table.contains_key(name))
        .collect();
    if !stray.is_empty() {
        panic!(
            "{}: the catalog declares what nothing types: {}; a signature in SPEC.md types it, \
             or UNNAMED in build.rs states it",
            commands.display(),
            stray.join(", ")
        );
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo always sets OUT_DIR"));
    let mut written = String::from(
        "// Written by `crates/server/build.rs` from `SPEC.md`; do not edit.\n\
         pub(crate) const ARG_TYPES: &[(&str, &str)] = &[\n",
    );
    for (name, kinds) in &table {
        written.push_str(&format!("    ({name:?}, {:?}),\n", kinds.join(" | ")));
    }
    written.push_str("];\n");
    std::fs::write(out.join("arg_types.rs"), written).expect("writing arg_types.rs");
}

/// Every argument the command signatures of SPEC type, by name, oldest spelling first.
///
/// # Invariant
///
/// A name whose signatures disagree keeps every spelling: `id` is a `Channel` in one
/// command and a `Session` in another, and the catalog publishes the union rather
/// than picking one caller's meaning for every caller.
fn declared(path: &Path, text: &str, problems: &mut Vec<String>) -> BTreeMap<String, Vec<String>> {
    let mut table: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut heading = String::new();
    let mut fenced = false;
    let mut lines = text.lines().enumerate();
    while let Some((at, line)) = lines.next() {
        if let Some(rest) = line.strip_prefix("## ") {
            heading = rest.trim().to_string();
            continue;
        }
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if !fenced || !DECLARING.contains(&heading.as_str()) {
            continue;
        }
        let Some(name) = signature(line) else {
            continue;
        };
        let mut whole = word(line);
        while !balanced(&whole) {
            let Some((_, next)) = lines.next() else {
                break;
            };
            whole.push(' ');
            whole.push_str(&word(next));
        }
        let stated = match arguments(&whole) {
            Ok(stated) => stated,
            Err(why) => {
                problems.push(format!("{}:{}: {name}: {why}", path.display(), at + 1));
                continue;
            }
        };
        for (arg, kind) in stated {
            if let Err(why) = spell(&kind) {
                problems.push(format!(
                    "{}:{}: {name}: {arg}: {why}",
                    path.display(),
                    at + 1
                ));
                continue;
            }
            let spellings = table.entry(arg).or_default();
            if !spellings.contains(&kind) {
                spellings.push(kind);
            }
        }
    }
    table
}

/// The command a signature line states, when it states one.
fn signature(line: &str) -> Option<String> {
    let head = line.trim_start();
    let head = head.strip_prefix("fn ").unwrap_or(head);
    let width = head
        .chars()
        .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
        .count();
    if width == 0 {
        return None;
    }
    let name = &head[..width];
    if name.as_bytes()[0].is_ascii_lowercase() && head[width..].starts_with('(') {
        Some(name.to_string())
    } else {
        None
    }
}

/// One line without its `#` annotation, spaces trimmed.
fn word(line: &str) -> String {
    line.split('#')
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Whether every `(` a signature opened is closed again.
fn balanced(text: &str) -> bool {
    let mut depth = 0i32;
    for c in text.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
    }
    depth <= 0
}

/// The `name: type` pairs of one signature, its defaults dropped.
fn arguments(signature: &str) -> Result<Vec<(String, String)>, String> {
    let open = signature
        .find('(')
        .ok_or_else(|| "a signature needs its arguments".to_string())?;
    let mut depth = 0i32;
    let mut close = None;
    for (at, c) in signature[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + at);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close.ok_or_else(|| "a signature's arguments are never closed".to_string())?;
    let mut arguments = Vec::new();
    for piece in split(&signature[open + 1..close]) {
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        let stated = piece.split('=').next().unwrap_or_default().trim();
        let (name, kind) = stated
            .split_once(':')
            .ok_or_else(|| format!("{piece:?} names no type"))?;
        let kind = kind.trim().trim_end_matches("{..}").trim();
        if name.trim().is_empty() || kind.is_empty() {
            return Err(format!("{piece:?} names no type"));
        }
        arguments.push((name.trim().to_string(), kind.to_string()));
    }
    Ok(arguments)
}

/// One comma-separated list, split where the comma is not inside brackets.
fn split(text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut depth = 0i32;
    let mut from = 0;
    for (at, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                pieces.push(&text[from..at]);
                from = at + 1;
            }
            _ => {}
        }
    }
    pieces.push(&text[from..]);
    pieces
}

/// One type spelling, when `protocol::argtype` knows it.
fn spell(kind: &str) -> Result<(), String> {
    protocol::argtype::schema_types(kind).map(|_| ())
}

/// Every argument name the catalog's own rows declare.
///
/// # Invariant
///
/// The rows are the catalog, and `arg`, `pos`, `kind_arg` and `kind_pos` are the four
/// ways a native row names one, each taking the name as its first literal. A name
/// built at runtime is not found here, which costs nothing: the check can only add
/// refusals to a build, never a missing type.
fn catalog_args(source: &str) -> Vec<String> {
    let mut names = Vec::new();
    for call in ["arg(", "pos(", "kind_arg(", "kind_pos("] {
        let mut rest = source;
        while let Some(at) = rest.find(call) {
            let before = rest[..at].chars().next_back();
            let starts = before.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
            let after = &rest[at + call.len()..];
            let quoted = after.trim_start().strip_prefix('"');
            if starts && let Some(quoted) = quoted {
                let name = quoted.split('"').next().unwrap_or_default();
                if !name.is_empty() && !names.contains(&name.to_string()) {
                    names.push(name.to_string());
                }
            }
            rest = &rest[at + call.len()..];
        }
    }
    names
}
