//! Desktop client pipe: one thread owns each client child, its stdin and stdout.
//!
//! Contract: `docs/notes/desktop-pipe.md`.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anyhow::Context;
use client::Args;
use client::child::Child;
use client::render_wire::{UiIntent, encode_intent};
use rune::Waker;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

pub enum Event {
    Frame(String),
    Ended(String),
}

type RestartSpec = (PathBuf, Option<PathBuf>);

enum Stop {
    Reap,
    Restart(RestartSpec),
    Exited,
}

pub struct Client {
    pub frames: Receiver<Event>,
    intents: UnboundedSender<UiIntent>,
    restart: UnboundedSender<RestartSpec>,
}

impl Client {
    pub fn send(&self, intent: UiIntent) -> bool {
        self.intents.send(intent).is_ok()
    }

    pub fn restart_client(&self, client: PathBuf, server_bin: Option<PathBuf>) -> bool {
        self.restart.send((client, server_bin)).is_ok()
    }
}

pub fn start(args: &Args, waker: &Waker) -> anyhow::Result<Client> {
    let (frame_sender, frames) = mpsc::channel();
    let (intent_sender, intents) = tokio::sync::mpsc::unbounded_channel();
    let (restart_sender, restart) = tokio::sync::mpsc::unbounded_channel();
    let args = owned_args(args);
    let waker = waker.clone();
    thread::spawn(move || {
        if let Err(error) = run(args, intents, restart, frame_sender.clone(), waker) {
            let _ = frame_sender.send(Event::Ended(format!("{error:#}")));
        }
    });
    Ok(Client {
        frames,
        intents: intent_sender,
        restart: restart_sender,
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
        evolve_receipt: None,
        evolve_wait_server: false,
        command: None,
    }
}

/// Runs one or more sequential client children on one thread until the window closes.
///
/// # Invariant
///
/// A client ends because its stdin closed or it exited, and its child handle is
/// awaited before any successor is spawned, so `client.lock` is never contested.
fn run(
    args: Args,
    mut intents: UnboundedReceiver<UiIntent>,
    mut restart: UnboundedReceiver<RestartSpec>,
    frames: Sender<Event>,
    waker: Waker,
) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the desktop client runtime")?;
    runtime.block_on(async move {
        let mut next: Option<RestartSpec> = None;
        loop {
            let Child {
                mut process,
                mut input,
                output,
                ..
            } = spawn_child(&args, next.take())?;
            let mut lines = BufReader::new(output).lines();
            let mut reaped = false;
            let stop = loop {
                tokio::select! {
                    line = lines.next_line() => {
                        match line {
                            Ok(Some(line)) => {
                                if frames.send(Event::Frame(line)).is_err() {
                                    break Stop::Reap;
                                }
                                waker();
                            }
                            Err(error) => return Err(error).context("reading gongga-client stdout"),
                            Ok(None) => break Stop::Reap,
                        }
                    }
                    intent = intents.recv() => {
                        let Some(intent) = intent else { break Stop::Reap; };
                        let quit = matches!(intent, UiIntent::Quit);
                        let encoded = encode_intent(&intent)?;
                        if input.write_all(encoded.as_bytes()).await.is_err()
                            || input.write_all(b"\n").await.is_err()
                            || input.flush().await.is_err()
                        {
                            break Stop::Reap;
                        }
                        if quit {
                            break Stop::Reap;
                        }
                    }
                    spec = restart.recv() => {
                        match spec {
                            Some(spec) => break Stop::Restart(spec),
                            None => break Stop::Reap,
                        }
                    }
                    status = process.wait() => {
                        let status = status.context("waiting for gongga-client")?;
                        reaped = true;
                        let reason = format!("gongga-client exited with {status}");
                        let _ = frames.send(Event::Ended(reason));
                        waker();
                        break Stop::Exited;
                    }
                }
            };
            drop(lines);
            drop(input);
            if !reaped {
                let _ = process.wait().await;
            }
            match stop {
                Stop::Restart(spec) => next = Some(spec),
                Stop::Reap | Stop::Exited => return Ok(()),
            }
        }
    })
}

fn spawn_child(args: &Args, spec: Option<RestartSpec>) -> anyhow::Result<Child> {
    match spec {
        Some((binary, server_bin)) => {
            client::child::spawn_program(args, &binary, server_bin.as_deref())
        }
        None => client::child::spawn(args),
    }
}
