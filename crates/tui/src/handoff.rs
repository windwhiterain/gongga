//! TUI process handoff.
//!
//! See `docs/notes/client-ui-evolve.md`.

use std::process::Stdio;

use anyhow::{Context, ensure};

use client::{Args, evolve::UiEvolve};
use ratatui_image::FontSize;
use ratatui_image::picker::{Picker, ProtocolType};

use crate::Tui;

const DRAFT: &str = "GONGGA_TUI_DRAFT";
const CURSOR: &str = "GONGGA_TUI_CURSOR";
pub(crate) const ATTACHED: &str = "GONGGA_TUI_ATTACHED";
pub(crate) const PICKER: &str = "GONGGA_TUI_PICKER";

pub(crate) fn attached() -> bool {
    std::env::var_os(ATTACHED).is_some()
}

/// Inherits the predecessor's terminal geometry.
pub(crate) fn terminal_picker() -> anyhow::Result<Picker> {
    let stated = std::env::var(PICKER).context("a successor TUI has no terminal geometry")?;
    let mut fields = stated.split(':');
    let protocol = match fields.next() {
        Some("halfblocks") => ProtocolType::Halfblocks,
        Some("sixel") => ProtocolType::Sixel,
        Some("kitty") => ProtocolType::Kitty,
        Some("iterm2") => ProtocolType::Iterm2,
        _ => anyhow::bail!("invalid successor terminal protocol"),
    };
    let width = fields
        .next()
        .context("successor terminal geometry has no cell width")?
        .parse::<u16>()
        .context("invalid successor terminal cell width")?;
    let height = fields
        .next()
        .context("successor terminal geometry has no cell height")?
        .parse::<u16>()
        .context("invalid successor terminal cell height")?;
    ensure!(fields.next().is_none(), "extra successor terminal geometry");
    ensure!(width != 0 && height != 0, "empty successor terminal cell");
    // Invariant: the same console was already measured; a second query would
    // compete with the successor's input reader.
    #[allow(deprecated)]
    let mut picker = Picker::from_fontsize(FontSize::new(width, height));
    picker.set_protocol_type(protocol);
    Ok(picker)
}

/// Restores the draft carried by a predecessor window, if this is a successor.
pub fn restore_input(tui: &mut Tui) {
    let Some(text) = std::env::var(DRAFT).ok() else {
        return;
    };
    let cursor = std::env::var(CURSOR)
        .ok()
        .and_then(|word| word.parse::<usize>().ok())
        .unwrap_or_else(|| text.len());
    tui.restore_input_at(&text, cursor);
}

/// Starts the staged window and keeps this process as its console supervisor.
pub async fn run(
    args: &Args,
    request: &UiEvolve,
    draft: (String, usize),
    show_cover: bool,
    predecessor: Option<u32>,
    tui: &mut Tui,
) -> anyhow::Result<()> {
    ensure!(
        request.tui.is_file(),
        "staged TUI {} is gone",
        request.tui.display()
    );
    ensure!(
        request.client.is_file(),
        "staged client {} is gone",
        request.client.display()
    );
    let mut arguments = client::child::window_arguments(args);
    if request.server {
        arguments.push("--evolve-wait-server".to_string());
    }
    // The window's own server is stopped by this handoff; start its replacement.
    if !request.server && request.server_bin.is_some() {
        arguments.push("--evolve-spawn-server".to_string());
    }
    if let Some(predecessor) = predecessor {
        arguments.push("--evolve-from".to_string());
        arguments.push(predecessor.to_string());
    }
    if let Some(path) = &request.receipt {
        arguments.push("--evolve-receipt".to_string());
        arguments.push(path.to_string_lossy().into_owned());
    }
    if let Some(path) = &request.phase {
        arguments.push("--evolve-phase".to_string());
        arguments.push(path.to_string_lossy().into_owned());
    }
    // A dismissed cover stays dismissed; only a cover still visible at handoff is
    // shown again by the successor.
    if !show_cover && !args.no_cover {
        arguments.push("--no_cover".to_string());
    }
    let mut command = tokio::process::Command::new(&request.tui);
    command
        .args(arguments)
        .env(DRAFT, draft.0)
        .env(CURSOR, draft.1.to_string())
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(false);
    if let Some(server) = &request.server_bin {
        command.env("GONGGA_SERVER_BIN", server);
    }
    // Invariant: the successor attaches before restore, so a successful handoff
    // never exposes the shell buffer.
    command.env(ATTACHED, "1");
    if let Some(picker) = tui.handoff_picker() {
        command.env(PICKER, picker);
    } else {
        command.env_remove(PICKER);
    }
    // Invariant: the reader owns a private stdin duplicate and stops before spawn.
    tui.stop_input();
    let mut child = command
        .spawn()
        .with_context(|| format!("starting staged TUI {}", request.tui.display()))?;
    let pid = child
        .id()
        .ok_or_else(|| anyhow::anyhow!("staged TUI has no pid"))?;
    let status = child
        .wait()
        .await
        .with_context(|| format!("waiting for staged TUI {pid}"))?;
    // Invariant: first-writer-wins keeps an earlier `ok` receipt intact.
    if let Some(path) = &request.receipt {
        let _ = client::protocol::evolve::write_receipt(
            path,
            false,
            std::process::id(),
            &format!("staged TUI {pid} exited with {status}"),
        );
    }
    if let Some(path) = &request.phase
        && !status.success()
    {
        let _ = client::protocol::evolve::fail_phase(
            path,
            std::process::id(),
            &format!("staged TUI {pid} exited with {status}"),
        );
    }
    ensure!(status.success(), "staged TUI {pid} exited with {status}");
    Ok(())
}
