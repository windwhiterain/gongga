//! Which runner a peer runs: one that speaks this build's protocol.
//!
//! See `docs/notes/server-remote.md`.
//!
//! # Invariant
//!
//! The answer speaks this build's protocol: a configured program is preferred, a placed
//! payload is named by the protocol rather than by the commit that built it, and what the
//! peer says at its greeting decides. A mismatch is run past, never argued with.

use std::path::Path;
use std::time::Duration;

use crate::remote::Endpoint;
use crate::remote::endpoint::peer_quote;
use crate::remote::transport::{ProtocolMismatch, Runner};

/// A runner for `endpoint`, greeted and speaking this build's protocol.
pub async fn runner(endpoint: &Endpoint, answer: Duration) -> anyhow::Result<Runner> {
    match endpoint {
        Endpoint::Local { .. } => anyhow::bail!("the local endpoint has no runner"),
        // A runner this machine starts is this build's own: there is nothing to choose.
        Endpoint::Direct { .. } => {
            return Runner::spawn(endpoint.runner_command()?, answer)
                .await
                .map_err(|e| endpoint.explain(e));
        }
        Endpoint::Remote { .. } => {}
    }
    // A named program is a preference; its greeting is not the whole answer: a
    // standalone relay is passed over.
    let preferred = match endpoint.configured_runner() {
        Some(words) => {
            if relays(endpoint, words).await {
                match greet(endpoint, words, answer).await {
                    Ok(runner) => return Ok(runner),
                    Err(error) => Some(error.to_string()),
                }
            } else {
                tracing::info!(
                    peer = %endpoint.describe(),
                    runner = %words,
                    "the configured runner has no relay beside it, so it cannot relay; \
                     placing this build's pair instead"
                );
                Some(format!("{words} has no relay beside it to relay with"))
            }
        }
        None => None,
    };
    let placed = match place(endpoint).await {
        Ok(placed) => placed,
        Err(error) => {
            return Err(match preferred {
                Some(why) => anyhow::anyhow!(
                    "the configured runner was refused first: {why}; then this build could not place its payload: {error}"
                ),
                None => error,
            });
        }
    };
    match greet(endpoint, &placed, answer).await {
        Ok(runner) => Ok(runner),
        Err(error) => Err(anyhow::anyhow!(
            "the runner this build placed on the peer ({placed}) did not answer: {error}{}",
            match preferred {
                Some(why) => format!("; the configured one was refused first: {why}"),
                None => String::new(),
            }
        )),
    }
}

/// Starts one program on the peer and keeps it only if it greeted with this protocol.
async fn greet(endpoint: &Endpoint, words: &str, answer: Duration) -> anyhow::Result<Runner> {
    let command = endpoint.peer_command(&words.split_whitespace().collect::<Vec<_>>())?;
    match Runner::spawn(command, answer).await {
        Ok(runner) => Ok(runner),
        Err(error) => match error.downcast::<ProtocolMismatch>() {
            Ok(mismatch) => Err(mismatch.into()),
            Err(error) => Err(error),
        },
    }
}

/// Whether the programs a configured runner names can relay, or are passed over.
///
/// # Invariant
///
/// Only a path can be inspected. A bare word means the peer's `PATH` resolves it, and
/// a distribution on `PATH` is one file that carries its own payload, so it is not
/// second-guessed here.
async fn relays(endpoint: &Endpoint, words: &str) -> bool {
    let Some(program) = words.split_whitespace().next() else {
        return false;
    };
    let Some(at) = program.rfind(['/', '\\']) else {
        return true;
    };
    let directory = &program[..at];
    let suffix = if is_dos(program) { ".exe" } else { "" };
    // The relay, not the server: a runner starts `gongga-relay` for a channel and
    // never runs a server of its own.
    let beside = format!("{directory}/gongga-relay{suffix}");
    run(endpoint, &format!("test -f {}", peer_quote(&beside)))
        .await
        .is_some()
}

/// Puts this build's payload on the peer, and answers the words that run its runner.
///
/// # Invariant
///
/// SPEC's `Bundled binary`: a directory holding this build's runner and relay is
/// answered without a transfer; one holding another build's is written beside, never over.
/// The name stays the protocol's -- that is what compatibility means -- and the bytes say
/// which pair is there.
async fn place(endpoint: &Endpoint) -> anyhow::Result<String> {
    let platform = peer_platform(endpoint).await?;
    let home = peer_home(endpoint).await?;
    let suffix = if is_dos(&home) { ".exe" } else { "" };
    let protocol = crate::remote::protocol::PROTOCOL;
    let directory = format!("{}/.gongga/payload/{}", peer_quote(&home), protocol);
    let there = |name: &str| format!("{directory}/gongga-{name}{suffix}");
    // What `scp` and the peer's own sftp both resolve from the account's home.
    let sent = |name: &str| format!(".gongga/payload/{protocol}/gongga-{name}{suffix}");
    // The bytes decide, not the presence: `bindir`'s identity is one hash on both sides.
    let (runner, relay) = local_payload(&platform)?;
    if holds(endpoint, &there("runner"), &runner).await
        && holds(endpoint, &there("relay"), &relay).await
    {
        return Ok(there("runner"));
    }
    run(endpoint, &format!("mkdir -p {directory}"))
        .await
        .ok_or_else(|| anyhow::anyhow!("the peer could not make {directory}"))?;
    // A name per copy per client: a stopped transfer leaves nothing runnable.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = |name: &str| format!("{}.{stamp}.new", sent(name));
    copy(endpoint, &runner, &staging("runner")).await?;
    copy(endpoint, &relay, &staging("relay")).await?;
    let moved = run(
        endpoint,
        &format!(
            "mv -f {r_new} {r} && mv -f {y_new} {y} && chmod +x {r} {y}",
            r_new = staging("runner"),
            r = there("runner"),
            y_new = staging("relay"),
            y = there("relay"),
        ),
    )
    .await;
    // A refused rename is not yet a failure: another client may have placed the pair.
    if moved.is_none()
        && !(holds(endpoint, &there("runner"), &runner).await
            && holds(endpoint, &there("relay"), &relay).await)
    {
        return Err(anyhow::anyhow!(
            "the peer took this build's payload but could not put it in place: {} is still absent",
            there("runner")
        ));
    }
    tracing::info!(peer = %endpoint.describe(), directory = %directory, "payload placed");
    // A payload program is one program, not a file that dispatches on its first word.
    Ok(there("runner"))
}

/// The platform a peer runs, as this machine names one: `<os>/<architecture>`.
///
/// # Invariant
///
/// Asked before anything is written: a payload for another platform has to exist beside
/// this build, and a peer that does not say what it runs cannot be placed on at all.
async fn peer_platform(endpoint: &Endpoint) -> anyhow::Result<String> {
    let said = run(endpoint, "uname -s -m").await.ok_or_else(|| {
        anyhow::anyhow!(
            "the peer did not identify its platform, so this build cannot place its payload; \
             install a distribution built for the peer and name its runner in remotes.toml"
        )
    })?;
    let mut words = said.split_whitespace();
    let (Some(kernel), Some(machine)) = (words.next(), words.next()) else {
        anyhow::bail!(
            "the peer gave an unreadable platform ({said:?}), so this build cannot place its \
             payload; install a distribution built for the peer and name its runner in \
             remotes.toml"
        );
    };
    Ok(format!(
        "{}/{}",
        peer_os(kernel),
        peer_architecture(machine)
    ))
}

/// The operating-system name Rust reports, from the peer's kernel name.
fn peer_os(kernel: &str) -> String {
    let kernel = kernel.to_ascii_lowercase();
    if kernel.starts_with("mingw") || kernel.starts_with("msys") || kernel.starts_with("cygwin") {
        "windows".to_string()
    } else if kernel == "darwin" {
        "macos".to_string()
    } else {
        kernel
    }
}

/// The architecture name Rust reports, from the peer's machine name.
fn peer_architecture(machine: &str) -> String {
    match machine.to_ascii_lowercase().as_str() {
        "amd64" => "x86_64".to_string(),
        "arm64" => "aarch64".to_string(),
        "i386" | "i486" | "i586" | "i686" => "x86".to_string(),
        other => other.to_string(),
    }
}

/// This build's two programs for one peer: the runner and the relay a channel
/// starts beside it.
///
/// # Invariant
///
/// A program is this build's own when the peer runs this platform, and a cross build
/// beside it (`gongga-runner.linux-x86_64.exe`) when the peer runs another. Nothing is
/// compiled here; a platform no build was made for is a refusal naming what to place.
/// See `docs/notes/server-remote.md`.
fn local_payload(platform: &str) -> anyhow::Result<(std::path::PathBuf, std::path::PathBuf)> {
    let me = std::env::current_exe().map_err(|e| anyhow::anyhow!("this program's path: {e}"))?;
    let directory = me
        .parent()
        .ok_or_else(|| anyhow::anyhow!("this program has no directory"))?;
    let suffix = std::env::consts::EXE_SUFFIX;
    let native = format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH);
    // Another platform's, tagged by it: `gongga-runner.linux-x86_64.exe`, `/` folded.
    let beside = |name: &str| match platform == native {
        true => directory.join(format!("gongga-{name}{suffix}")),
        false => {
            let tag = platform.replace('/', "-");
            directory.join(format!("gongga-{name}.{tag}{suffix}"))
        }
    };
    let (runner, relay) = (beside("runner"), beside("relay"));
    for path in [&runner, &relay] {
        if !path.is_file() {
            // Build another platform's pair only under `remote`. A missing pair names the switch, not a bare path to guess.
            let hint = match platform == native {
                true => "; run the remote-sync repair from this checkout: scripts/build.sh --remote-only (the remote skill's \"When the peer is behind\")"
                    .to_string(),
                false => ", and this build carries no other platform's programs: \
                         install one made with `--features remote`, or run the remote-sync \
                         repair from this checkout: scripts/build.sh --remote-only (the \
                         remote skill's \"When the peer is behind\")"
                    .to_string(),
            };
            anyhow::bail!(
                "this build cannot place itself on a {platform} peer: {} is not beside it{hint}",
                path.display()
            );
        }
    }
    Ok((runner, relay))
}

/// Whether the peer's copy of `at` holds the same bytes as this machine's `source`.
///
/// # Invariant
///
/// One digest, `bindir`'s, computed on each side over the whole file: this machine reads
/// the program it is about to send, the peer reads the one it holds. A size or a timestamp
/// would call two builds of one commit the same. An unreadable file answers false, so the
/// caller places it instead of serving it.
async fn holds(endpoint: &Endpoint, at: &str, source: &Path) -> bool {
    let Some(want) = bindir::digest(source) else {
        return false;
    };
    let asked = run(endpoint, &bindir::digest_shell(&peer_quote(at))).await;
    matches!(asked.map(|said| said.trim().to_string()), Some(got) if got == want)
}

/// Where the peer's own home is, in a spelling its shell can use again.
async fn peer_home(endpoint: &Endpoint) -> anyhow::Result<String> {
    const ASK: Duration = Duration::from_secs(30);
    let said = run(endpoint, "cd ~ && { pwd -W 2>/dev/null || pwd; }")
        .await
        .ok_or_else(|| {
            anyhow::anyhow!(
                "the peer did not say where its home is, so this build cannot place its \
                 payload there ({ASK:?} is what one answer may take)"
            )
        })?;
    let text = said
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| anyhow::anyhow!("the peer answered with no home directory"))?;
    Ok(text.trim_end_matches('/').to_string())
}

/// Runs one script in the peer's own shell and answers what it printed, if it worked.
async fn run(endpoint: &Endpoint, script: &str) -> Option<String> {
    let mut command = endpoint.peer_command(&["bash", "-lc", script]).ok()?;
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(ONE_STEP, command.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        tracing::debug!(
            peer = %endpoint.describe(),
            script,
            stderr = %String::from_utf8_lossy(&output.stderr).trim(),
            "the peer refused a placement step"
        );
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Copies one file to the peer, at a path its own side resolves.
///
/// # Invariant
///
/// The exit status is the proof, with the runner's greeting after it: a copy that
/// failed leaves a file this build must not then try to run.
async fn copy(endpoint: &Endpoint, local: &Path, remote: &str) -> anyhow::Result<()> {
    let mut command = endpoint.copy_command(local, remote)?;
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(ONE_STEP, command.output())
        .await
        .map_err(|_| anyhow::anyhow!("copying {} to the peer took too long", local.display()))?
        .map_err(|e| anyhow::anyhow!("could not copy {} to the peer: {e}", local.display()))?;
    if !output.status.success() {
        anyhow::bail!(
            "the peer did not take {}: {}",
            local.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// How long one placement step may take: a copy of this build, not a command of anyone's.
const ONE_STEP: Duration = Duration::from_secs(300);

/// Whether a path the peer printed is a Windows one.
fn is_dos(path: &str) -> bool {
    path.len() > 2 && path.as_bytes()[1] == b':' && path.as_bytes()[0].is_ascii_alphabetic()
}
