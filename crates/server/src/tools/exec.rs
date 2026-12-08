//! `exec`: a program a session runs, and what it has said since.
//!
//! See `docs/notes/server-channel.md`.

use std::time::Duration;

use serde_json::Value;

use crate::tools::{Cmd, ToolContext, ToolOutcome};

/// What a call that states no `wait` waits for.
///
/// # Invariant
///
/// A default, never a ceiling: `wait: 0` is no wait at all, and the fault bound is
/// the only thing that ends a call this tool did not ask to end.
pub const DEFAULT_WAIT: Duration = Duration::from_secs(4);
#[derive(Debug, Clone, Copy)]
pub struct Wait {
    pub default: Duration,
}

/// SPEC's `exec`: starts a program as a channel, or speaks to the one `id` names.
pub struct ExecTool {
    pub wait: Wait,
    /// One program, read to its end, stopped before the answer. See
    /// `docs/notes/server-channel.md`.
    pub stateless: bool,
}

impl Cmd for ExecTool {
    fn run<'a>(
        &'a self,
        args: Value,
        ctx: &'a ToolContext,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ToolOutcome> + Send + 'a>> {
        Box::pin(async move {
            let bin = text(&args, "bin");
            // SPEC: `gongga_cli` selects the command route; `exec` owns its wait.
            let command_route = bin == Some("gongga_cli");
            // A stateless row names its channel after the call, so no earlier program is
            // met and nothing outlives the answer.
            let asked: Option<String> = match self.stateless {
                true => Some(format!(
                    "{}/{}",
                    crate::tools::channel::stem(bin.unwrap_or("run")),
                    ctx.call_id
                )),
                false => text(&args, "id").map(str::to_string),
            };
            // A path in a namespace, however it is spelled: Git Bash rewrites a leading
            // `/` into one of this machine's.
            let asked = asked.map(|id| id.trim_start_matches('/').to_string());
            // SPEC's default: `/{name}/default`, named by the program itself.
            let id = match (&bin, &asked) {
                (_, Some(id)) => id.clone(),
                (Some(bin), None) => format!("{}/default", crate::tools::channel::stem(bin)),
                (None, None) => {
                    return ToolOutcome::err(
                        "`exec` needs `bin` to start a program, or the `id` of a channel \
                         already running",
                    );
                }
            };
            let mut running = match ctx.channels.find(&ctx.session, &id) {
                Ok(running) => running,
                Err(why) => return ToolOutcome::err(why),
            };
            // A channel is its program, so a name whose program ended is free.
            if args.get("args").is_some_and(|a| !a.is_null())
                && let Some(row) = running.as_ref()
                && ctx.channels.reap(row).await.is_some()
            {
                running = None;
            }
            let bin = match (bin, &running) {
                // SPEC: a name already speaks for the program it was started with.
                (Some(bin), Some(row))
                    if crate::tools::channel::stem(&row.program)
                        != crate::tools::channel::stem(if command_route {
                            "python"
                        } else {
                            bin
                        }) =>
                {
                    return ToolOutcome::err(format!(
                        "channel {id:?} runs {:?}, not {bin:?}: give the call another `id`, or \
                         `del_channel {id}` first",
                        row.program
                    ));
                }
                (Some(bin), _) => bin.to_string(),
                (None, Some(row)) => row.program.clone(),
                (None, None) => {
                    return ToolOutcome::err(format!(
                        "no channel {id:?} in this session, and no `bin` to start one"
                    ));
                }
            };
            let bin = if command_route {
                "python".to_string()
            } else {
                bin
            };
            // SPEC: `args` are words that start a program; a name already running is spoken to.
            let mut words = match args.get("args") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(words)) => {
                    let mut out = Vec::with_capacity(words.len());
                    for word in words {
                        match word.as_str() {
                            Some(word) => out.push(word.to_string()),
                            None => {
                                return ToolOutcome::err(format!(
                                    "`args` is a list of words, and one of them is {}",
                                    crate::tools::json_type(word)
                                ));
                            }
                        }
                    }
                    out
                }
                Some(other) => {
                    return ToolOutcome::err(format!(
                        "`args` is a list of words, and this is {}",
                        crate::tools::json_type(other)
                    ));
                }
            };
            if running.is_none() {
                let mut env = ctx.env.clone();
                if command_route {
                    let script = crate::ship::python(&ctx.home).join("gongga_cli.py");
                    if !script.is_file() {
                        return ToolOutcome::err(format!(
                            "the gongga_cli route has no client at {}",
                            script.display()
                        ));
                    }
                    words.insert(0, script.to_string_lossy().into_owned());
                    env.retain(|(name, _)| name != "GONGGA_KEY");
                    env.push(("GONGGA_KEY".to_string(), ctx.key.clone()));
                }
                // A channel's machine is settled at creation; the command route stays local.
                let stated_cwd = match protocol::argtype::given(&args, "cwd") {
                    protocol::Given::Value(value) => value.as_str().map(str::trim),
                    _ => None,
                }
                .filter(|cwd| !cwd.is_empty());
                let (remote, cwd, from_session) = if command_route {
                    (None, ctx.home.clone(), false)
                } else {
                    match stated_cwd {
                        Some(text) => match crate::space::stated(text) {
                            Ok(stated) => {
                                let peer = stated.peer().map(str::to_string);
                                match stated.directory() {
                                    Some(directory) => {
                                        (peer, std::path::PathBuf::from(directory), false)
                                    }
                                    // The machine and no directory: the machine's own, or the
                                    // session's when it is the session's machine.
                                    None if peer == ctx.remote
                                        && !ctx.cwd.as_os_str().is_empty() =>
                                    {
                                        (peer, ctx.cwd.clone(), true)
                                    }
                                    None => (peer, std::path::PathBuf::from("."), false),
                                }
                            }
                            Err(why) => return ToolOutcome::err(why),
                        },
                        // Omitted: the session's own machine and directory, when it has one.
                        None if !ctx.cwd.as_os_str().is_empty() => {
                            (ctx.remote.clone(), ctx.cwd.clone(), true)
                        }
                        None => (ctx.remote.clone(), std::path::PathBuf::from("."), false),
                    }
                };
                // `is_dir` is this machine's: a peer's directory is the peer's to refuse.
                if remote.is_none() && !cwd.is_dir() {
                    return ToolOutcome::err(if from_session {
                        format!(
                            "this session's directory {:?} is not on this machine, so this \n                             call has nowhere to start; state a `cwd` for it",
                            cwd.display()
                        )
                    } else {
                        format!(
                            "no directory {:?} on this machine; a call's `cwd` is a \n                             directory that machine has",
                            cwd.display()
                        )
                    });
                }
                // The home this program runs in is not one it may delete by a shape
                // this build can read. See `tools::destructive`.
                let mut said = String::with_capacity(words.iter().map(String::len).sum());
                said.push_str(&bin);
                for word in &words {
                    said.push(' ');
                    said.push_str(word);
                }
                if let Some(refusal) = crate::tools::destructive::refuses(
                    crate::prompts::shared(),
                    &ctx.home,
                    Some(&cwd),
                    &said,
                ) {
                    return ToolOutcome::err(refusal);
                }
                if let Err(why) = ctx
                    .channels
                    .start(
                        &ctx.session,
                        &bin,
                        &words,
                        remote.as_deref(),
                        &cwd,
                        &env,
                        &id,
                    )
                    .await
                {
                    return ToolOutcome::err(why);
                }
            }
            let tail = ctx.events.as_ref().map(|sink| crate::tools::channel::Tail {
                sink,
                call_id: &ctx.call_id,
            });
            if self.stateless {
                return read_to_end(ctx, &id, tail.as_ref()).await;
            }
            // What a call writes into a running program is the same question as what it
            // starts one with: a line here is a command too. The channel's own
            // directory is not known to this call, so a relative path is not placed.
            let input = args.get("input").and_then(Value::as_str);
            if let Some(input) = input
                && let Some(refusal) = crate::tools::destructive::refuses(
                    crate::prompts::shared(),
                    &ctx.home,
                    None,
                    input,
                )
            {
                return ToolOutcome::err(refusal);
            }
            let outcome = ctx
                .channels
                .talk(
                    &ctx.session,
                    &id,
                    input,
                    wait_of(&args, self.wait.default),
                    args.get("until").and_then(Value::as_str),
                    Some(&ctx.cancel),
                    Some(&ctx.inbox),
                    tail.as_ref(),
                )
                .await;
            answer(outcome)
        })
    }
}

/// One argument as a word, when the call gave one that is not blank.
fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|word| !word.is_empty())
}

/// How long this call waits: absent is the default, `0` is not waiting at all.
fn wait_of(args: &Value, default: Duration) -> Duration {
    match args.get("wait").and_then(Value::as_u64) {
        Some(0) => Duration::ZERO,
        Some(millis) => Duration::from_millis(millis),
        None => default,
    }
}

/// Reads one program until it ends, then stops it and answers with everything it said.
///
/// # Invariant
///
/// A poll, never a ceiling: each round asks for whatever has arrived and the loop ends
/// with the program, so a long build is not cut short and a runaway one is the turn's
/// cancel to stop. The channel is stopped before the answer, because a stateless call
/// leaves nothing behind. See `docs/notes/server-channel.md`.
async fn read_to_end(
    ctx: &ToolContext,
    id: &str,
    tail: Option<&crate::tools::channel::Tail<'_>>,
) -> ToolOutcome {
    let mut said = String::new();
    let mut spent = std::time::Instant::now();
    loop {
        let outcome = ctx
            .channels
            .talk(
                &ctx.session,
                id,
                None,
                POLL,
                None,
                Some(&ctx.cancel),
                Some(&ctx.inbox),
                tail,
            )
            .await;
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(why) => {
                let _ = ctx.channels.stop(&ctx.session, id).await;
                return ToolOutcome::err(why);
            }
        };
        said.push_str(&outcome.output);
        if outcome.exit.is_some() {
            let mut answer = outcome.to_json();
            answer["output"] = Value::String(std::mem::take(&mut said));
            answer["waited"] = Value::String(format!("{:?}", spent.elapsed()));
            let _ = ctx.channels.stop(&ctx.session, id).await;
            return ToolOutcome::ok(answer.to_string());
        }
        if ctx.cancel.is_cancelled() {
            let _ = ctx.channels.stop(&ctx.session, id).await;
            return ToolOutcome::err("the call was cancelled before the program ended");
        }
        spent = spent;
    }
}

/// How long one round of a stateless read waits before it looks again.
const POLL: Duration = Duration::from_millis(200);

/// What a call answers, as JSON; the call layer caps it, not this tool.
fn answer(outcome: Result<crate::tools::channel::Outcome, String>) -> ToolOutcome {
    match outcome {
        Ok(outcome) => ToolOutcome::ok(outcome.to_json().to_string()),
        Err(why) => ToolOutcome::err(why),
    }
}
