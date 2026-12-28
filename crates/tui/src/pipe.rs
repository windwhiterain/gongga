//! The terminal as a front-end of the client process.
//!
//! See `DESIGN.md` §1, "形态 2", and `docs/notes/client-pipe.md`.
//!
//! # Invariant
//!
//! The window owns the pipes and the drawing; the child owns the loop, the
//! journal and the link to the server. Closing stdin is the window going away,
//! and an ended stdout is the child going away. Neither polls the other's pid.

use anyhow::Context;
use client::render_wire::{RenderMessage, UiIntent, encode_intent};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::ChildStdin;
use tokio::sync::mpsc;

use crate::{Tui, UiEvent, closing, run};

/// One intent on the child's stdin, flushed so a keystroke is not held back.
async fn send(input: &mut ChildStdin, intent: &UiIntent) -> anyhow::Result<()> {
    let encoded = encode_intent(intent)?;
    input.write_all(encoded.as_bytes()).await?;
    input.flush().await?;
    Ok(())
}

/// How often a running call's clock is asked for a frame.
///
/// # Invariant
///
/// Shorter than the tenth of a second the duration prints, so no number is drawn
/// late, and asked for only while something runs (`Tui::is_running`): an idle window
/// still draws nothing it was not sent.
const CLOCK: std::time::Duration = std::time::Duration::from_millis(100);

/// Runs the window over the two pipes until either end goes away.
pub async fn run(args: &client::Args) -> anyhow::Result<()> {
    // A terminal that cannot open must not leave a child or a reader behind.
    let mut tui = Tui::for_pipe(!args.no_cover)?;
    let (open_tx, mut open_rx) = mpsc::unbounded_channel::<crate::OpenFinished>();
    tui.configure_links(open_tx, client::link::server_is_local(&args.conn.server));
    crate::handoff::restore_input(&mut tui);
    tui.draw()?;
    let client::child::Child {
        mut process,
        mut input,
        output,
        log: _,
    } = client::child::spawn(args)?;

    // One reader owns stdout; the loop never holds two mutable borrows of the Tui.
    let (tx, mut rx) = mpsc::unbounded_channel::<anyhow::Result<RenderMessage>>();
    // The writer owns stdin. Never wait: a slow client would stop input, the clock, and drawing.
    let (out, mut intents) = mpsc::unbounded_channel::<UiIntent>();
    let writer = tokio::spawn(async move {
        while let Some(intent) = intents.recv().await {
            if send(&mut input, &intent).await.is_err() {
                break;
            }
            if matches!(intent, UiIntent::Quit) {
                break;
            }
        }
        input
    });
    let reader = tokio::spawn(async move {
        let mut lines = BufReader::new(output).lines();
        while let Some(line) = lines
            .next_line()
            .await
            .context("reading the client's stdout")?
        {
            // A closed window still drains stdout until the child's writer exits.
            if !tx.is_closed() {
                let frame = serde_json::from_str::<RenderMessage>(&line)
                    .context("decoding a frame from the client's stdout");
                let _ = tx.send(frame);
            }
        }
        anyhow::Ok(())
    });

    // The loop owns the deadline. Fresh sleeps yield to other waits, letting frequent frames hold the row.
    let mut next_tick = tokio::time::Instant::now() + CLOCK;
    let mut handover = None;
    let mut handoff_ready_written = args.evolve_receipt.is_none();
    let result = 'events: loop {
        tokio::select! {
            biased;
            _ = closing::asked() => break Ok(()),
            // A running tool's clock is the one row that moves with no event.
            _ = tokio::time::sleep_until(next_tick), if tui.is_running() => {
                next_tick = tokio::time::Instant::now() + CLOCK;
                tui.tick();
                if let Err(e) = tui.draw() {
                    break Err(e);
                }
            }
            event = tui.next_event() => {
                let Some(event) = event else { break Ok(()); };
                if let UiEvent::Intent(intent) = event {
                    let quit = matches!(&intent, UiIntent::Quit);
                    if out.send(intent).is_err() {
                        break Ok(());
                    }
                    // The window's own intent ends the window. Waiting for the
                    // child's stdout would make a slow exit look like a stuck key.
                    if quit {
                        break Ok(());
                    }
                }
            }
            done = open_rx.recv() => {
                if let Some(done) = done {
                    tui.open_finished(done);
                    if let Err(e) = tui.draw() {
                        break Err(e);
                    }
                }
            }
            frame = rx.recv() => {
                let Some(frame) = frame else { break Ok(()); };
                // New arrivals return through the keyboard branch before the next batch.
                let queued = rx.len();
                let frames = std::iter::once(frame)
                    .chain((0..queued).map_while(|_| rx.try_recv().ok()));
                for frame in frames {
                    let frame = match frame {
                        Ok(frame) => frame,
                        Err(error) => break 'events Err(error),
                    };
                    if !handoff_ready_written
                        && let RenderMessage::EvolveReady { protocol: peer } = &frame
                        && let Some(path) = &args.evolve_receipt
                    {
                        let pid = std::process::id();
                        match client::protocol::evolve::write_receipt(
                            path,
                            true,
                            pid,
                            &format!("successor TUI pid {pid} ready (client speaks {peer})"),
                        ) {
                            Ok(()) => {
                                if let Some(phase) = args.evolve_phase.as_deref() {
                                    let _ = client::protocol::evolve::mark_phase(
                                        phase,
                                        client::protocol::evolve::HandoffPhase::Ready,
                                        pid,
                                        &format!("successor TUI ready; client speaks {peer}"),
                                    );
                                }
                                handoff_ready_written = true;
                            }
                            Err(error) => tui.say(
                                client::LineKind::Error,
                                format!("writing the handoff receipt failed: {error}"),
                            ),
                        }
                    }
                    // A successor server owns `settled`; the window settles a
                    // kept server only.
                    if matches!(&frame, RenderMessage::Server { label: Some(_), .. })
                        && !args.evolve_wait_server
                        && !args.evolve_spawn_server
                        && let Some(phase) = args.evolve_phase.as_deref()
                    {
                        let _ = client::protocol::evolve::mark_phase(
                            phase,
                            client::protocol::evolve::HandoffPhase::Settled,
                            std::process::id(),
                            "successor client connected to the server",
                        );
                    }
                    if let RenderMessage::Evolve {
                        client,
                        tui,
                        server_bin,
                        receipt,
                        phase,
                        server,
                    } = frame
                    {
                        handover = Some(client::evolve::UiEvolve {
                            client,
                            tui,
                            server_bin,
                            receipt,
                            phase,
                            server,
                        });
                        break 'events Ok(());
                    }
                    if let Some(intent) = run::apply_frame(&mut tui, frame)
                        && out.send(intent).is_err()
                    {
                        break 'events Ok(());
                    }
                }
                if let Err(e) = tui.draw() {
                    break Err(e);
                }
            }
        }
    };
    // Close stdin to end the child's loop while draining stdout. Dropping the writer's queue closes the pipe.
    drop(out);
    drop(rx);
    if handover.is_some() {
        // Invariant: the successor inherits the live alternate screen; restoring
        // here would expose the shell buffer.
        tui.stop_input();
        tui.set_status("evolving".to_string());
        tui.draw()?;
    }
    let restored = handover.is_none().then(|| tui.restore());
    let _ = writer.await;
    let predecessor = process.id();
    let waited = process.wait().await.context("waiting for gongga-client");
    reader.abort();
    let read = reader.await;
    result?;
    if let Some(restored) = restored {
        restored?;
    }
    waited?;
    match read {
        Ok(result) => result?,
        Err(error) if error.is_cancelled() => {}
        Err(error) => return Err(error.into()),
    }
    let draft = tui.input_line();
    let show_cover = tui.cover_visible();
    match handover {
        Some(request) => {
            let outcome =
                crate::handoff::run(args, &request, draft, show_cover, predecessor, &mut tui).await;
            if let (Some(path), Err(error)) = (&request.receipt, &outcome) {
                let _ = client::protocol::evolve::write_receipt(
                    path,
                    false,
                    std::process::id(),
                    &format!("staged TUI handoff failed: {error:#}"),
                );
            }
            if let (Some(path), Err(error)) = (&request.phase, &outcome) {
                let _ = client::protocol::evolve::fail_phase(
                    path,
                    std::process::id(),
                    &format!("staged TUI handoff failed: {error:#}"),
                );
            }
            outcome
        }
        None => Ok(()),
    }
}
