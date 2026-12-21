//! `gongga-desktop`: the Rune window and its direct client child.
//!
//! See `docs/notes/desktop-main.md`.

mod args;
mod model;
mod pipe;

use std::process::ExitCode;
use std::sync::mpsc;

use client::Args;
use client::render_wire::UiIntent;
use model::Model;
use rune::tok::{self, type_};
use rune::{
    App, AppSpec, Cx, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, Waker, col, el, row, text,
    text_input,
};

struct State {
    args: Option<Result<Args, String>>,
    client: Option<pipe::Client>,
    model: Model,
    draft: TextEdit,
}

impl State {
    fn new() -> Self {
        let args = args::parse(rune::extra_args())
            .map(|parsed| parsed.client)
            .map_err(|error| format!("{error:#}"));
        Self {
            args: Some(args),
            client: None,
            model: Model::default(),
            draft: TextEdit::new(""),
        }
    }

    fn send(&self, intent: UiIntent) -> bool {
        self.client
            .as_ref()
            .is_some_and(|client| client.intents.send(intent).is_ok())
    }
}

fn setup(state: &mut State, waker: Waker) {
    let args = match state.args.take() {
        Some(Ok(args)) => args,
        Some(Err(error)) => {
            state.model.ended = Some(error);
            return;
        }
        None => return,
    };
    // A snapshot starts no client unless the caller names an owned home or endpoint.
    if rune::tooling::headless_run().is_some()
        && args.conn.home.is_none()
        && args.conn.client_home.is_none()
        && args.conn.server.is_none()
    {
        state.model.status = "headless preview".to_string();
        return;
    }
    match pipe::start(&args, &waker) {
        Ok(client) => {
            state.client = Some(client);
            state.model.status = "connecting".to_string();
        }
        Err(error) => state.model.ended = Some(format!("{error:#}")),
    }
}

fn poll(state: &mut State, _: f64, tx: &mut Tx) -> bool {
    let Some(client) = &state.client else {
        return false;
    };
    let mut changed = false;
    loop {
        let event = match client.frames.try_recv() {
            Ok(event) => event,
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                state.model.ended = Some("the client pipe closed".to_string());
                tx.quit();
                break;
            }
        };
        changed = true;
        match event {
            pipe::Event::Frame(line) => state.model.apply(&line),
            pipe::Event::Ended(error) => {
                state.model.ended = Some(error);
                tx.quit();
                break;
            }
        }
    }
    changed
}

fn submit(state: &mut State, _: &mut Tx) {
    let line = state.draft.text.clone();
    if line.trim().is_empty() {
        return;
    }
    if state.send(UiIntent::Submit { line }) {
        state.draft.clear();
    }
}

fn quit(state: &mut State, tx: &mut Tx) {
    state.send(UiIntent::Quit);
    tx.quit();
}

fn on_key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Command('q') {
        quit(state, tx);
        true
    } else {
        false
    }
}

fn view(state: &State, cx: &mut Cx<State>) -> El {
    let theme = tok::theme(cx.system_dark());
    let status = state.model.ended.as_ref().unwrap_or(&state.model.status);
    let header = row()
        .w_full()
        .center_y()
        .gap(12.0)
        .padding(12.0)
        .child(text("Gongga").font(type_::TITLE).color(theme.text))
        .child(
            text(status)
                .font(type_::LABEL)
                .color(theme.text_secondary)
                .grow(1.0),
        )
        .child(
            el().key("quit")
                .role("button")
                .label("Quit Gongga")
                .padding(8.0)
                .radius(8.0)
                .fill(theme.control_off)
                .child(text("Quit").color(theme.text))
                .on_press(quit),
        );
    let mut sessions = col().w_full().gap(6.0);
    if state.model.sessions.is_empty() {
        sessions = sessions.child(text("No sessions").color(theme.text_secondary));
    }
    for (index, session) in state.model.sessions.iter().enumerate() {
        sessions = sessions.child(
            text(session.clone())
                .key(format!("session-{index}"))
                .font(type_::BODY)
                .color(theme.text)
                .w_full()
                .padding(8.0)
                .radius(6.0),
        );
    }
    let sidebar = col()
        .key("sessions")
        .w(220.0)
        .h_full()
        .shrink()
        .padding(12.0)
        .gap(12.0)
        .fill(theme.card)
        .child(
            text("Sessions")
                .font(type_::LABEL)
                .color(theme.text_secondary),
        )
        .child(
            sessions
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .grow(1.0),
        );
    let mut transcript = col().w_full().gap(10.0).padding(16.0);
    for (index, entry) in state.model.entries.iter().enumerate() {
        let body = if entry.tag.is_empty() {
            entry.text.clone()
        } else if entry.text.is_empty() {
            entry.tag.clone()
        } else {
            format!("{}\n{}", entry.tag, entry.text)
        };
        transcript = transcript.child(
            text(body)
                .key(format!("entry-{index}"))
                .font(type_::BODY)
                .color(theme.text)
                .w_full()
                .padding(12.0)
                .radius(8.0)
                .fill(theme.card),
        );
    }
    let transcript = col()
        .key("transcript")
        .w_full()
        .grow(1.0)
        .shrink()
        .scroll(ScrollSpec { stick_bottom: true })
        .child(transcript);
    let composer = text_input(&state.draft, type_::BODY)
        .key("composer")
        .label("Message")
        .placeholder("Message", theme.text_secondary)
        .color(theme.text)
        .grow(1.0)
        .h(52.0)
        .padding(12.0)
        .radius(10.0)
        .fill(theme.card)
        .on_edit(|state: &mut State| &mut state.draft)
        .on_submit(submit);
    let send = el()
        .key("send")
        .role("button")
        .label("Send message")
        .disabled(state.draft.text.trim().is_empty())
        .padding(12.0)
        .radius(10.0)
        .fill(theme.control_off)
        .child(text("Send").color(theme.text))
        .on_press(submit);
    col()
        .w_full()
        .h_full()
        .fill(theme.bg)
        .child(header)
        .child(
            row()
                .w_full()
                .grow(1.0)
                .shrink()
                .child(sidebar)
                .child(transcript),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .padding(12.0)
                .child(composer)
                .child(send),
        )
}

fn main() -> ExitCode {
    let spec = AppSpec::<State> {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Gongga", (1280.0, 800.0), State::new, view)
    };
    match App::new(spec).try_run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gongga-desktop: {error}");
            ExitCode::FAILURE
        }
    }
}
