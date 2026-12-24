//! Reading a model's habitual argument names at the call layer.
//!
//! See `docs/notes/model-aliases.md`.
//!
//! # Invariant
//!
//! This is a reading, never a rewrite: the call's stored row keeps the model's
//! own arguments, and only the arguments handed to the tool are translated. A
//! command door (`tool_cmd::run`) never passes here -- an alias is a fact about
//! one model's spelling, not about a command.

use serde_json::Value;

/// Reads every alias registered for this tool as the parameter it names.
///
/// # Invariant
///
/// A call that states both the parameter and its alias is refused, never
/// silently resolved: two values for one parameter have no honest winner.
/// Registration guarantees an alias is never a parameter the tool declares and
/// one alias name has one parameter per (model, tool), so the renames below
/// cannot collide with each other or with a declared name.
pub fn apply(
    aliases: &[crate::aliases::Alias],
    tool: &str,
    args: &mut Value,
) -> Result<(), String> {
    let Some(map) = args.as_object_mut() else {
        // A non-object is the argument check's refusal, in its own words.
        return Ok(());
    };
    for alias in aliases.iter().filter(|a| a.tool == tool) {
        if !map.contains_key(&alias.alias) {
            continue;
        }
        if map.contains_key(&alias.parameter) {
            return Err(format!(
                "`{tool}` did not run: both `{}` and its alias `{}` are present; state one of them",
                alias.parameter, alias.alias
            ));
        }
        if let Some(value) = map.remove(&alias.alias) {
            map.insert(alias.parameter.clone(), value);
        }
    }
    Ok(())
}
