//! `gongga-desktop`: the Rune window and its direct client child.
//!
//! See `docs/notes/desktop-main.md`.

mod args;
mod model;
mod pipe;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::process::ExitCode;
use std::sync::mpsc;

use client::Args;
use client::complete::Completion;
use client::protocol::{Operation, SelectGesture};
use client::render_wire::UiIntent;
use model::{Effect, Model};
use rune::tok::{self, type_};
use rune::{
    App, AppSpec, Cx, El, Key, KeyEvent, PhysicalInput, PhysicalKeyCode, ScrollSpec, TextEdit, Tx,
    Waker, col, el, row, text, text_input,
};

struct State {
    args: Option<Result<Args, String>>,
    client: Option<pipe::Client>,
    model: Model,
    draft: TextEdit,
    completion: Option<Completion>,
    open_entries: HashSet<String>,
    history: Vec<String>,
    measurements: RefCell<HashMap<String, (usize, usize)>>,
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
            completion: None,
            open_entries: HashSet::new(),
            history: Vec::new(),
            measurements: RefCell::new(HashMap::new()),
        }
    }

    fn send(&self, intent: UiIntent) -> bool {
        self.client
            .as_ref()
            .is_some_and(|client| client.intents.send(intent).is_ok())
    }

    fn cursor(&self) -> usize {
        self.draft
            .carets()
            .first()
            .map(|caret| caret.focus)
            .unwrap_or(0)
    }

    fn request_completion(&self) {
        let line = self.draft.text.clone();
        let cursor = self.cursor();
        self.send(UiIntent::Complete { line, cursor });
    }

    fn edited(&mut self) {
        self.completion = None;
        self.request_completion();
    }

    fn accept_completion(&mut self, index: usize) {
        let Some(mut completion) = self.completion.clone() else {
            return;
        };
        if completion.items.get(index).is_none() {
            return;
        }
        completion.selected = index;
        let Some(item) = completion.current().cloned() else {
            return;
        };
        let Some((start, end, replacement, caret)) = completion.apply(&item) else {
            return;
        };
        let mut line = completion.line;
        line.replace_range(start..end, &replacement);
        self.draft.replace_text(line);
        self.draft.set_caret(caret);
        self.completion = None;
        self.request_completion();
    }

    fn select_session(&self, session: String, tx: &Tx) {
        let mods = tx.mods();
        let gesture = if mods.cmd || mods.ctrl {
            SelectGesture::Toggle
        } else if mods.shift || mods.alt {
            SelectGesture::Range
        } else {
            SelectGesture::Plain
        };
        let visible = self
            .model
            .sessions
            .iter()
            .map(|session| session.name.clone())
            .collect();
        self.send(UiIntent::Operate {
            operation: Operation::SelectSession {
                session,
                gesture,
                visible,
            },
        });
    }

    fn report_measurements(&self, cx: &Cx<State>) {
        let Some(measure) = cx.layout("measure") else {
            return;
        };
        let advance = measure[2] / 4.0;
        if advance <= 0.0 {
            return;
        }
        let windows = if self.model.shown.is_empty() {
            self.model
                .sessions
                .iter()
                .map(|session| session.name.clone())
                .collect::<Vec<_>>()
        } else {
            self.model.shown.clone()
        };
        let mut measurements = self.measurements.borrow_mut();
        for window in windows {
            let Some(rect) = cx.layout(&format!("pane-{window}")) else {
                continue;
            };
            let room = (rect[3] / 20.0).floor().max(1.0) as usize;
            let columns = (rect[2] / advance).floor().max(1.0) as usize;
            if measurements.insert(window.clone(), (room, columns)) == Some((room, columns)) {
                continue;
            }
            self.send(UiIntent::Room {
                windows: vec![(window.clone(), room)],
            });
            self.send(UiIntent::Columns {
                windows: vec![(window.clone(), columns)],
            });
            self.send(UiIntent::Viewport {
                windows: vec![(window, 0, room.saturating_sub(1), true)],
            });
        }
    }

    fn page(&self, older: bool) {
        let windows = self
            .model
            .shown
            .iter()
            .map(|window| {
                let count = self
                    .model
                    .entries
                    .iter()
                    .filter(|entry| entry.window == *window)
                    .count();
                let last = count.saturating_sub(1);
                if older {
                    (window.clone(), 0, 0, false)
                } else {
                    (window.clone(), last, last, true)
                }
            })
            .collect();
        self.send(UiIntent::Viewport { windows });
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
            pipe::Event::Frame(line) => match state.model.apply(&line) {
                Effect::None => {}
                Effect::Draft(text) => {
                    state.draft.replace_text(text);
                    state.draft.set_caret(state.draft.text.len());
                    state.completion = None;
                }
                Effect::Completion(completion) => {
                    if completion.line == state.draft.text
                        && completion.cursor == state.cursor()
                        && !completion.items.is_empty()
                    {
                        state.completion = Some(completion);
                    }
                }
            },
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
    if state.send(UiIntent::Submit { line: line.clone() }) {
        state.history.push(line);
        state.draft.clear();
        state.completion = None;
    }
}

fn quit(state: &mut State, tx: &mut Tx) {
    state.send(UiIntent::Quit);
    tx.quit();
}

fn completion_physical(state: &mut State, input: &PhysicalInput, _: &mut Tx) -> bool {
    let PhysicalInput::Key {
        key, pressed: true, ..
    } = input
    else {
        return false;
    };
    if state.completion.is_none() {
        return false;
    }
    match key {
        PhysicalKeyCode::Tab => {
            state.accept_completion(
                state
                    .completion
                    .as_ref()
                    .map(|completion| completion.selected)
                    .unwrap_or(0),
            );
            true
        }
        PhysicalKeyCode::ArrowUp => {
            if let Some(completion) = &mut state.completion {
                completion.move_selection(-1);
            }
            true
        }
        PhysicalKeyCode::ArrowDown => {
            if let Some(completion) = &mut state.completion {
                completion.move_selection(1);
            }
            true
        }
        PhysicalKeyCode::Escape => {
            state.completion = None;
            true
        }
        _ => false,
    }
}

fn on_key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Command('q') {
        quit(state, tx);
        true
    } else {
        false
    }
}

fn sticky(state: &mut State, session: String, _: &mut Tx) {
    state.send(UiIntent::Operate {
        operation: Operation::StickySession { session },
    });
}

fn delete_session(state: &mut State, session: String, _: &mut Tx) {
    state.send(UiIntent::Operate {
        operation: Operation::DeleteSession { session },
    });
}

fn toggle_entry(state: &mut State, key: String, _: &mut Tx) {
    if !state.open_entries.insert(key.clone()) {
        state.open_entries.remove(&key);
    }
}

fn copy_entry(_state: &mut State, text: String, tx: &mut Tx) {
    tx.copy(text);
}

fn session_row(state: &State, index: usize, theme: &tok::Theme) -> El {
    let session = &state.model.sessions[index];
    let name = session.name.clone();
    let selected = state.model.sticky.as_ref() == Some(&name);
    let marker = if selected { "● " } else { "" };
    let label = format!("{marker}{}", session.name);
    let press_name = name.clone();
    let sticky_name = name.clone();
    let delete_name = name;
    let row = el()
        .key(format!("session-{index}"))
        .role("button")
        .label(session.name.clone())
        .focusable(true)
        .w_full()
        .padding(8.0)
        .radius(6.0)
        .fill(if selected {
            theme.control_off
        } else {
            theme.card
        })
        .child(text(label).font(type_::BODY).color(theme.text))
        .on_press(move |state: &mut State, tx: &mut Tx| {
            state.select_session(press_name.clone(), tx);
        })
        .on_secondary_press(
            move |state: &mut State, _: rune::PointerPress, tx: &mut Tx| {
                sticky(state, sticky_name.clone(), tx);
            },
        )
        .on_key(move |state: &mut State, event: &KeyEvent, tx: &mut Tx| {
            if event.key == Key::Delete {
                delete_session(state, delete_name.clone(), tx);
                true
            } else {
                false
            }
        });
    row.child(
        text(session.status.clone())
            .font(type_::LABEL)
            .color(theme.text_secondary),
    )
}

fn entry_view(state: &State, window: &str, index: usize, theme: &tok::Theme) -> El {
    let entry = &state.model.entries[index];
    let open = entry.key.is_empty() || state.open_entries.contains(&entry.key);
    let body = if entry.tag.is_empty() {
        entry.text.clone()
    } else if entry.text.is_empty() || !open {
        entry.tag.clone()
    } else {
        format!("{}\n{}", entry.tag, entry.text)
    };
    let key = format!("entry-{window}-{index}");
    let copy_key = format!("copy-{window}-{index}");
    let copy_text = if entry.text.is_empty() {
        entry.tag.clone()
    } else {
        entry.text.clone()
    };
    let fold_key = entry.key.clone();
    row()
        .key(key)
        .w_full()
        .gap(8.0)
        .child(
            text(body)
                .font(type_::BODY.lh(20.0))
                .color(theme.text)
                .grow(1.0)
                .padding(12.0)
                .radius(8.0)
                .fill(theme.card)
                .on_press(move |state: &mut State, tx: &mut Tx| {
                    if !fold_key.is_empty() {
                        toggle_entry(state, fold_key.clone(), tx);
                    }
                }),
        )
        .child(
            el().key(copy_key)
                .role("button")
                .label("Copy entry")
                .padding(8.0)
                .radius(8.0)
                .fill(theme.control_off)
                .child(text("Copy").color(theme.text_secondary))
                .on_press(move |state: &mut State, tx: &mut Tx| {
                    copy_entry(state, copy_text.clone(), tx);
                }),
        )
}

fn pane(state: &State, window: &str, theme: &tok::Theme) -> El {
    let mut body = col().w_full().gap(10.0).padding(12.0);
    let mut count = 0;
    for (index, entry) in state.model.entries.iter().enumerate() {
        if entry.window == window {
            body = body.child(entry_view(state, window, index, theme));
            count += 1;
        }
    }
    if count == 0 {
        body = body.child(text("No messages").color(theme.text_secondary));
    }
    col()
        .key(format!("pane-{window}"))
        .w_full()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .child(
            text(window)
                .font(type_::LABEL)
                .color(theme.text_secondary)
                .w_full()
                .padding(12.0),
        )
        .child(
            col()
                .w_full()
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: true })
                .child(body),
        )
}

fn transcript(state: &State, theme: &tok::Theme) -> El {
    let windows = if state.model.shown.is_empty() {
        state
            .model
            .sessions
            .iter()
            .map(|row| row.name.clone())
            .collect()
    } else {
        state.model.shown.clone()
    };
    let mut panes = row().w_full().grow(1.0).shrink();
    for window in &windows {
        panes = panes.child(pane(state, window, theme));
    }
    if windows.is_empty() {
        panes = panes.child(text("Select a session").color(theme.text_secondary));
    }
    panes
}

fn completion_popup(state: &State, theme: &tok::Theme) -> El {
    let Some(completion) = &state.completion else {
        return el();
    };
    let mut list = col().w_full().gap(2.0);
    for (index, item) in completion.items.iter().enumerate() {
        let selected = index == completion.selected;
        list = list.child(
            el().key(format!("completion-{index}"))
                .role("option")
                .label(item.label.clone())
                .w_full()
                .padding(8.0)
                .radius(6.0)
                .fill(if selected {
                    theme.control_off
                } else {
                    theme.card
                })
                .child(text(item.label.clone()).color(theme.text).grow(1.0))
                .child(text(item.detail.clone()).color(theme.text_secondary))
                .on_press(move |state: &mut State, _: &mut Tx| {
                    state.accept_completion(index);
                }),
        );
    }
    col()
        .key("completion")
        .w_full()
        .shrink()
        .padding(8.0)
        .radius(10.0)
        .fill(theme.bg)
        .child(list.scroll(ScrollSpec {
            stick_bottom: false,
        }))
}

fn view(state: &State, cx: &mut Cx<State>) -> El {
    state.report_measurements(cx);
    let theme = tok::theme(cx.system_dark());
    let status = state.model.ended.as_ref().unwrap_or(&state.model.status);
    let server = if state.model.server.is_empty() {
        String::new()
    } else {
        format!(" · {}", state.model.server)
    };
    let header = row()
        .w_full()
        .center_y()
        .gap(12.0)
        .padding(12.0)
        .child(text("Gongga").font(type_::TITLE).color(theme.text))
        .child(
            text(format!("{status}{server}"))
                .font(type_::LABEL)
                .color(theme.text_secondary)
                .grow(1.0),
        )
        .child(
            el().key("older")
                .role("button")
                .label("Older messages")
                .padding(8.0)
                .radius(8.0)
                .fill(theme.control_off)
                .child(text("Older").color(theme.text))
                .on_press(|state: &mut State, _: &mut Tx| state.page(true)),
        )
        .child(
            el().key("newer")
                .role("button")
                .label("Newer messages")
                .padding(8.0)
                .radius(8.0)
                .fill(theme.control_off)
                .child(text("Newer").color(theme.text))
                .on_press(|state: &mut State, _: &mut Tx| state.page(false)),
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
    for index in 0..state.model.sessions.len() {
        sessions = sessions.child(session_row(state, index, &theme));
    }
    let mut quota = col().w_full().gap(4.0);
    for row in &state.model.quota {
        quota = quota.child(
            text(row.text.clone())
                .font(type_::LABEL)
                .color(theme.text_secondary),
        );
    }
    let sidebar = col()
        .key("sessions")
        .w(240.0)
        .h_full()
        .min_h(0.0)
        .shrink()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(12.0)
        .gap(12.0)
        .fill(theme.card)
        .child(
            text("Sessions")
                .font(type_::LABEL)
                .color(theme.text_secondary),
        )
        .child(sessions)
        .child(quota);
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
        .on_edit(|state: &mut State| {
            state.edited();
            &mut state.draft
        })
        .on_physical_input(completion_physical)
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
                .h_full()
                .grow(1.0)
                .shrink()
                .child(sidebar)
                .child(transcript(state, &theme)),
        )
        .child(completion_popup(state, &theme))
        .child(
            text("0000")
                .key("measure")
                .font(type_::BODY.mono())
                .opacity(0.0),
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
    if args::help_requested() {
        print!("{}", args::help());
        return ExitCode::SUCCESS;
    }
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
