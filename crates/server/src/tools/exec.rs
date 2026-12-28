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
    fn printed(&self, args: &Value, ctx: &ToolContext) -> Option<crate::tools::Printed> {
        // The command route runs beside this server's home, never on a peer.
        if text(args, "bin") == Some("gongga_cli") {
            return Some(crate::tools::Printed {
                remote: None,
                dir: ctx.home.clone(),
            });
        }
        // A channel keeps the machine and directory it was started in.
        if let Some(id) = channel_named(self.stateless, args, ctx)
            && let Ok(Some(row)) = ctx.channels.find(&ctx.session, &id)
        {
            return Some(crate::tools::Printed {
                remote: row.remote,
                dir: std::path::PathBuf::from(row.dir),
            });
        }
        // A start runs where the session stands, unless `cwd` names another machine
        // or directory, as the start itself reads it.
        let stated = match protocol::argtype::given(args, "cwd") {
            protocol::Given::Value(value) => value.as_str().map(str::trim),
            _ => None,
        }
        .filter(|cwd| !cwd.is_empty());
        match crate::tools::channel_directory(stated, ctx.remote.as_deref(), &ctx.cwd) {
            Ok((remote, dir, _)) => Some(crate::tools::Printed { remote, dir }),
            Err(_) => None,
        }
    }

    fn run<'a>(
        &'a self,
        args: Value,
        ctx: &'a ToolContext,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ToolOutcome> + Send + 'a>> {
        Box::pin(async move {
            let bin = text(&args, "bin");
            // SPEC: persistence is read only when a channel starts; an existing row
            // keeps the value it was created with.
            let persistent = args
                .get("persistent")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            // SPEC: detachment is startup state too; an existing channel keeps the
            // value it was started with.
            let detached = args
                .get("detached")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            // SPEC: `gongga_cli` selects the command route; `exec` owns its wait.
            let command_route = bin == Some("gongga_cli");
            let Some(id) = channel_named(self.stateless, &args, ctx) else {
                return ToolOutcome::err(
                    "`exec` needs `bin` to start a program, or the `id` of a channel \
                     already running",
                );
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
                         `del_channel path={id:?}` first",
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
            // Invariant: an existing channel refuses `args`: the channel already exists.
            if running.is_some() && args.get("args").is_some_and(|a| !a.is_null()) {
                return ToolOutcome::err(format!(
                    "channel {id:?} already exists: `args` starts a program, and this channel \
                     is already running; give the call another `id`, write to it with \
                     `input`, or `del_channel path={id:?}` first"
                ));
            }
            // SPEC: `args` are words that start a program; a name already running is spoken to.
            let mut words = match args.get("args") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(words)) => {
                    let mut out = Vec::with_capacity(words.len());
                    for word in words {
                        // Invariant: one array element is one process word; a non-string
                        // element reaches the program as its compact JSON text.
                        out.push(crate::json_schema::string_word(word));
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
                // A channel's machine is settled at creation; the command route stays local.
                let stated_cwd = match protocol::argtype::given(&args, "cwd") {
                    protocol::Given::Value(value) => value.as_str().map(str::trim),
                    _ => None,
                }
                .filter(|cwd| !cwd.is_empty());
                let (remote, cwd, from_session) = if command_route {
                    (None, ctx.home.clone(), false)
                } else {
                    match crate::tools::channel_directory(
                        stated_cwd,
                        ctx.remote.as_deref(),
                        &ctx.cwd,
                    ) {
                        Ok(directory) => directory,
                        Err(why) => return ToolOutcome::err(why),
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
                // A channel's env belongs to its machine: nothing from here for a peer.
                let mut program: Option<String> = None;
                let env = if command_route {
                    let mut env = ctx.env.clone();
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
                    env
                } else if is_ptc(&bin) {
                    let kernel =
                        match crate::tools::skill_env::ptc_kernel(ctx, remote.as_deref()).await {
                            Ok(kernel) => kernel,
                            Err(why) => return ToolOutcome::err(why),
                        };
                    program = Some(kernel.program);
                    words = kernel.args;
                    kernel.env
                } else if remote.is_some() {
                    Vec::new()
                } else {
                    ctx.env.clone()
                };
                // A refused shape never reaches a program. See `tools::destructive`.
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
                        program.as_deref(),
                        &words,
                        remote.as_deref(),
                        &cwd,
                        &env,
                        persistent,
                        detached,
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
                max_chars: ctx.output_cap,
                streamed_chars: std::sync::atomic::AtomicUsize::new(0),
            });
            if self.stateless {
                return read_to_end(ctx, &id, tail.as_ref()).await;
            }
            // A line written to a running program is a command too; an unknown cwd
            // leaves a relative path unplaced.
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
                    ctx.wait(args.get("wait").and_then(Value::as_u64), self.wait.default),
                    args.get("until").and_then(Value::as_str),
                    Some(&ctx.cancel),
                    Some(&ctx.inbox),
                    tail.as_ref(),
                )
                .await;
            let outcome = match outcome {
                Ok(outcome) => {
                    // Non-persistent channels end on command exit or marker match;
                    // timeout and interruption leave them running.
                    if (outcome.matched || outcome.exit.is_some())
                        && let Err(why) = ctx.channels.stop_after_end(&ctx.session, &id).await
                    {
                        return ToolOutcome::err(why);
                    }
                    Ok(outcome)
                }
                Err(why) => Err(why),
            };
            answer(outcome)
        })
    }
}

/// Whether `bin` is the PTC kernel's channel identity: its stem without `.cmd`/`.exe`.
///
/// # Invariant
///
/// The name picks only the program a new channel starts; a channel already running is
/// spoken to by its `id`, whatever program its row was recorded with.
fn is_ptc(bin: &str) -> bool {
    let name = bin
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(bin)
        .to_ascii_lowercase();
    let stem = name
        .strip_suffix(".cmd")
        .or_else(|| name.strip_suffix(".exe"))
        .unwrap_or(&name);
    stem == "gongga-ptc"
}

/// One argument as a word, when the call gave one that is not blank.
fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|word| !word.is_empty())
}

/// The channel one `exec` call names: its id, its program's default, or the one a
/// stateless row makes.
///
/// # Invariant
///
/// One reading of "which channel is this call about", for the call that runs it and
/// the one that says where its output was written: the two cannot name different
/// channels. A leading `/` is dropped, because Git Bash rewrites one into a path of
/// this machine's.
fn channel_named(stateless: bool, args: &Value, ctx: &ToolContext) -> Option<String> {
    let bin = text(args, "bin");
    // A stateless row names its channel after the call, so no earlier program is met
    // and nothing outlives the answer.
    let asked: Option<String> = match stateless {
        true => Some(format!(
            "{}/{}",
            crate::tools::channel::stem(bin.unwrap_or("run")),
            ctx.call_id
        )),
        false => text(args, "id").map(str::to_string),
    };
    let asked = asked.map(|id| id.trim_start_matches('/').to_string());
    match (bin, asked) {
        (_, Some(id)) => Some(id),
        (Some(bin), None) => Some(format!("{}/default", crate::tools::channel::stem(bin))),
        (None, None) => None,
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
            return ToolOutcome::of(answer, true);
        }
        if ctx.cancel.is_cancelled() {
            let mut answer = outcome.to_json();
            answer["output"] = Value::String(std::mem::take(&mut said));
            answer["waited"] = Value::String(format!("{:?}", spent.elapsed()));
            let _ = ctx.channels.stop(&ctx.session, id).await;
            return ToolOutcome::of(answer, false);
        }
        spent = spent;
    }
}

/// How long one round of a stateless read waits before it looks again.
const POLL: Duration = Duration::from_millis(200);

/// What a call answers, as JSON; the call layer caps it, not this tool.
fn answer(outcome: Result<crate::tools::channel::Outcome, String>) -> ToolOutcome {
    match outcome {
        Ok(outcome) => ToolOutcome::of(outcome.to_json(), true),
        Err(why) => ToolOutcome::err(why),
    }
}
