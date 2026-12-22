//! Desktop client pipe.
//!
//! Contract: `docs/notes/desktop-pipe.md`.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anyhow::{Context, ensure};
use client::Args;
use client::child::Child;
use client::render_wire::{UiIntent, encode_intent};
use rune::Waker;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::ChildStdin;

pub enum Event {
    Frame(String),
    Ended(String),
}

pub struct Client {
    pub frames: Receiver<Event>,
    pub intents: tokio::sync::mpsc::UnboundedSender<UiIntent>,
}

pub fn start(args: &Args, waker: &Waker) -> anyhow::Result<Client> {
    let (frame_sender, frames) = mpsc::channel();
    let (intent_sender, intents) = tokio::sync::mpsc::unbounded_channel();
    let args = owned_args(args);
    let waker = waker.clone();
    thread::spawn(move || {
        if let Err(error) = run(args, intents, frame_sender.clone(), waker) {
            let _ = frame_sender.send(Event::Ended(error.to_string()));
        }
    });
    Ok(Client {
        frames,
        intents: intent_sender,
    })
}

fn owned_args(args: &Args) -> Args {
    Args {
        conn: args.conn.clone(),
        client_only: args.client_only,
        no_cover: args.no_cover,
        force: args.force,
        parent: None,
        evolve_from: None,
        command: None,
    }
}

fn run(
    args: Args,
    intents: tokio::sync::mpsc::UnboundedReceiver<UiIntent>,
    frames: Sender<Event>,
    waker: Waker,
) -> anyhow::Result<()> {
    let Child {
        mut process,
        input,
        output,
        ..
    } = client::child::spawn(&args)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the desktop client runtime")?;
    runtime.block_on(async move {
        let reader = tokio::spawn(read_frames(output, frames, waker));
        let writer = tokio::spawn(write_intents(input, intents));
        let status = process.wait().await.context("waiting for gongga-client")?;
        writer.abort();
        let _ = writer.await;
        let read = reader.await.context("joining the client reader")?;
        read?;
        ensure!(status.success(), "gongga-client exited with {status}");
        Ok(())
    })
}

async fn read_frames(
    output: tokio::process::ChildStdout,
    frames: Sender<Event>,
    waker: Waker,
) -> anyhow::Result<()> {
    let mut lines = BufReader::new(output).lines();
    while let Some(line) = lines
        .next_line()
        .await
        .context("reading gongga-client stdout")?
    {
        if frames.send(Event::Frame(line)).is_err() {
            break;
        }
        waker();
    }
    Ok(())
}

async fn write_intents(
    mut input: ChildStdin,
    mut intents: tokio::sync::mpsc::UnboundedReceiver<UiIntent>,
) -> anyhow::Result<()> {
    while let Some(intent) = intents.recv().await {
        let line = encode_intent(&intent)?;
        input
            .write_all(line.as_bytes())
            .await
            .context("writing a desktop intent")?;
        input
            .write_all(b"\n")
            .await
            .context("ending a desktop intent")?;
        input.flush().await.context("flushing a desktop intent")?;
    }
    Ok(())
}
