//! Sticky arguments and shown windows: the client's own state in `client.toml`.
//!
//! See `docs/notes/cli-commands.md`.

use std::collections::BTreeSet;

use serde_json::Value;

use protocol::{ArgSpec, Args, CommandSpec};

/// Every sticky type a command can actually take.
///
/// # Invariant
///
/// Every type SPEC marks sticky, and nothing else: an argument's `kind` and a
/// structured field's `kind`, whether or not the slot has a default. One list for
/// `set_sticky`, `--type` and the write-back. See `docs/notes/client-commands.md`.
pub fn sticky_kinds(commands: &[CommandSpec]) -> Vec<String> {
    let mut kinds = BTreeSet::new();
    for command in commands {
        for arg in &command.args {
            let fillable = arg.required || (arg.schema.is_some() && !arg.update);
            if let Some(kind) = &arg.kind
                && fillable
            {
                kinds.insert(kind.clone());
            }
            if let Some(schema) = &arg.schema {
                field_kinds(schema, &mut kinds);
            }
        }
    }
    kinds.into_iter().collect()
}

fn field_kinds(schema: &serde_json::Value, kinds: &mut BTreeSet<String>) {
    for property in protocol::argschema::properties(schema)
        .into_iter()
        .flatten()
        .map(|(_, property)| property)
    {
        if let Some(kind) = protocol::argschema::kind(property) {
            kinds.insert(kind.to_string());
        }
        if protocol::argschema::is_struct(property) {
            field_kinds(property, kinds);
        }
    }
}

/// Binds a line's tokens to a published spec. See `next_unfilled`.
///
/// # Invariant
///
/// The spec is the only syntax the caller knows: an unknown command is not
/// parsed, and a token naming nothing in it is a typo said as such. A value may
/// start with `--` only in the `--flag=--value` spelling.
pub fn parse_args(tokens: &[String], spec: Option<&CommandSpec>) -> anyhow::Result<Args> {
    let flags: Vec<&ArgSpec> = spec.map(|s| s.args.iter().collect()).unwrap_or_default();
    let takes = |name: &str| flags.iter().any(|a| a.name == name);
    let mut args = Args::new();
    // One past what the last token bound, a flag as much as a bare word.
    let mut cursor = 0;
    let mut i = 0;
    while i < tokens.len() {
        let token = &tokens[i];
        if token.starts_with("--") {
            let flag = token.trim_start_matches('-');
            if let Some((name, value)) = flag.split_once('=') {
                if !takes(name) {
                    anyhow::bail!(
                        "{} has no argument --{name}; it takes {}",
                        spec.map(|s| s.name.as_str()).unwrap_or("this command"),
                        signature(spec),
                    );
                }
                insert_once(&mut args, spec, name, value)?;
                cursor = after_arg(spec, name).unwrap_or(cursor);
                i += 1;
            } else {
                if !takes(flag) {
                    anyhow::bail!(
                        "{} has no argument --{flag}; it takes {}",
                        spec.map(|s| s.name.as_str()).unwrap_or("this command"),
                        signature(spec),
                    );
                }
                let value = tokens
                    .get(i + 1)
                    .ok_or_else(|| anyhow::anyhow!("--{flag} needs a value"))?;
                insert_once(&mut args, spec, flag, value)?;
                cursor = after_arg(spec, flag).unwrap_or(cursor);
                i += 2;
            }
        } else {
            let Some(at) = spec.and_then(|s| next_unfilled(s, &args, cursor)) else {
                anyhow::bail!(
                    "unexpected argument {token:?}; {} takes {}",
                    spec.map(|s| s.name.as_str()).unwrap_or("this command"),
                    signature(spec),
                );
            };
            let name = spec.map(|s| s.args[at].name.clone()).unwrap_or_default();
            insert_once(&mut args, spec, &name, token)?;
            cursor = at + 1;
            i += 1;
        }
    }
    Ok(args)
}

/// The cursor a parameter leaves behind: the index right after it.
///
/// # Invariant
///
/// One past the parameter whatever spelling bound it: a flag and a bare word
/// move one cursor, and naming a parameter behind it pulls it back. Binding one
/// twice is [`insert_once`]'s refusal.
pub fn after_arg(spec: Option<&CommandSpec>, name: &str) -> Option<usize> {
    let spec = spec?;
    spec.args
        .iter()
        .position(|a| a.name == name)
        .map(|at| at + 1)
}

/// Where a bare word at `cursor` lands.
///
/// # Invariant
///
/// The first unfilled parameter from the cursor, else the first unfilled one from
/// the start -- the rule a nameless value binds by, and the one both the parser
/// and the completion walk, so a popup offers what a word lands on. Nothing binds
/// twice, so position reaches each parameter where it is declared; the wrap keeps
/// a flag ahead of the line from stranding what is behind it.
pub fn next_unfilled(spec: &CommandSpec, bound: &Args, cursor: usize) -> Option<usize> {
    let unfilled = |(_, a): &(usize, &ArgSpec)| !bound.contains_key(&a.name);
    spec.args
        .iter()
        .enumerate()
        .skip(cursor)
        .find(unfilled)
        .or_else(|| spec.args.iter().enumerate().find(unfilled))
        .map(|(at, _)| at)
}

/// A repeated argument is a contradiction, whatever spellings it was given.
fn insert_once(
    args: &mut Args,
    spec: Option<&CommandSpec>,
    name: &str,
    value: &str,
) -> anyhow::Result<()> {
    if args.contains_key(name) {
        anyhow::bail!("argument --{name} given twice");
    }
    // The word a line spells, as the value the argument's own type declares: a line
    // is text, and the type is what it holds.
    let type_of = spec
        .and_then(|spec| spec.args.iter().find(|a| a.name == name))
        .map(|a| a.type_of.as_str())
        .unwrap_or("str");
    let value = protocol::argtype::value_of(type_of, value)
        .map_err(|why| anyhow::anyhow!("--{name}: {why}"))?;
    args.insert(name.to_string(), value);
    Ok(())
}

/// Whether a command line spells this argument bare, in the catalog's own order.
///
/// # Invariant
///
/// An argument the line cannot leave out is spelled `<hint>` and one that has a
/// default `[--name <hint>]`: Python puts every defaulted parameter after the
/// required ones, so the required prefix of the catalog is the bare one. Nothing on
/// the wire says this; a bare word binds the first unfilled argument either way.
pub fn bare(arg: &ArgSpec) -> bool {
    arg.required
}

/// The one-line syntax of a command: `<hint>` for what it cannot leave out,
/// `[--name <hint>]` for what it can.
pub fn signature(spec: Option<&CommandSpec>) -> String {
    let Some(spec) = spec else {
        return "nothing".to_string();
    };
    if spec.args.is_empty() {
        return "nothing".to_string();
    }
    spec.args
        .iter()
        .map(|a| {
            let hint = a.value_hint.as_deref().unwrap_or(&a.name);
            if bare(a) {
                format!("<{hint}>")
            } else {
                format!("[--{} <{}>]", a.name, hint)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Renders bound arguments back to a command line: the required ones bare, in order.
pub fn render_args(args: &Args, spec: Option<&CommandSpec>) -> String {
    let mut out = String::new();
    if let Some(spec) = spec {
        for arg in spec.args.iter().filter(|a| bare(a)) {
            if let Some(value) = args.get(&arg.name) {
                out.push(' ');
                out.push_str(&render_value(value));
            }
        }
    }
    for (k, v) in args.iter() {
        if spec
            .map(|s| s.args.iter().any(|a| bare(a) && a.name == *k))
            .unwrap_or(false)
        {
            continue;
        }
        out.push_str(&format!(" --{k} {}", render_value(v)));
    }
    out
}

/// One value as it reads on a command line: a string bare unless it has a space.
fn render_value(value: &Value) -> String {
    match value.as_str() {
        Some(word) if !word.contains(' ') => word.to_string(),
        Some(word) => format!("\"{word}\""),
        None => value.to_string(),
    }
}
