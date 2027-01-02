//! The window's own state and the gestures that turn into `UiIntent`s.
//!
//! # Invariant
//!
//! State that belongs to the transcript journal stays in `gongga-client`. This
//! struct holds drawing input, fold view choices and the last reported geometry.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use client::Args;
use client::complete::{CompletionSession, CompletionUpdate};
use client::protocol::{Operation, SelectGesture};
use client::render_wire::UiIntent;
use client::{LineKind, protocol};
use rune::{Cx, Key, KeyEvent, PhysicalInput, PhysicalKeyCode, PopupItem, PopupMenu, TextEdit, Tx};

use crate::model::{Effect, Model, wall_millis};
use crate::pipe;

pub struct State {
    pub client_args: Option<Args>,
    pub client: Option<pipe::Client>,
    pub model: Model,
    pub draft: TextEdit,
    pub completion: CompletionSession,
    pub fold_overrides: HashMap<String, bool>,
    pub folded_groups: BTreeSet<String>,
    pub expanded_headers: BTreeSet<String>,
    pub history: Vec<String>,
    pub history_pos: Option<usize>,
    pub command_open: bool,
    pub sidebar_open: bool,
    pub theme_dark: Option<bool>,
    pub measurements: RefCell<HashMap<String, (usize, usize)>>,
    pub line_metrics: RefCell<(f32, f32)>,
    /// Last sent viewport ordinals; interval changes clear this cache.
    pub views: HashMap<String, (usize, usize, bool)>,
    /// Last virtual-row range, retained while `views` is invalid.
    pub ranges: HashMap<String, (usize, usize)>,
    pub follows: HashMap<String, bool>,
    pub server_local: bool,
    pub local_cwd: PathBuf,
    pub link_fetcher: client::link::SnapshotFetcher,
}

impl State {
    pub fn new(client_args: Args) -> Self {
        let server_local = client::link::server_is_local(&client_args.conn.server);
        let local_cwd = std::env::current_dir().unwrap_or_default();
        let link_fetcher = client::link::SnapshotFetcher::new(&local_cwd, "desktop");
        Self {
            client_args: Some(client_args),
            client: None,
            model: Model::default(),
            draft: TextEdit::new(""),
            completion: CompletionSession::default(),
            fold_overrides: HashMap::new(),
            folded_groups: BTreeSet::new(),
            expanded_headers: BTreeSet::new(),
            history: Vec::new(),
            history_pos: None,
            command_open: true,
            sidebar_open: true,
            theme_dark: None,
            measurements: RefCell::new(HashMap::new()),
            line_metrics: RefCell::new((18.0, 7.0)),
            views: HashMap::new(),
            ranges: HashMap::new(),
            follows: HashMap::new(),
            server_local,
            local_cwd,
            link_fetcher,
        }
    }

    pub fn send(&self, intent: UiIntent) -> bool {
        self.client
            .as_ref()
            .is_some_and(|client| client.send(intent))
    }

    pub fn cursor(&self) -> usize {
        let raw = self
            .draft
            .carets()
            .first()
            .map(|caret| caret.focus)
            .unwrap_or(0);
        let mut at = raw.min(self.draft.text.len());
        while at > 0 && !self.draft.text.is_char_boundary(at) {
            at -= 1;
        }
        at
    }

    fn request_completion(&mut self) {
        let line = self.draft.text.clone();
        let cursor = self.cursor();
        self.completion.refresh_pipe(&line, cursor);
        self.send(UiIntent::Complete { line, cursor });
    }

    pub fn insert_draft_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.completion.close();
        self.draft.insert(text);
    }

    pub fn apply_completion(&mut self, chosen: Option<usize>) {
        let update = self.completion.accept_pipe(chosen);
        self.apply_completion_update(update);
    }

    fn apply_completion_update(&mut self, update: CompletionUpdate) {
        if let Some((text, caret)) = update.edit {
            self.draft.replace_text(text);
            let max_caret = self.draft.text.len();
            self.draft.set_caret(caret.min(max_caret));
            self.history_pos = None;
        }
        if let Some((line, cursor)) = update.request {
            self.send(UiIntent::Complete { line, cursor });
        }
    }

    fn sync_completion_line(&mut self) {
        let line = self.draft.text.clone();
        let cursor = self.cursor();
        if self.completion.line_changed(&line, cursor) {
            self.send(UiIntent::Complete { line, cursor });
        }
    }

    pub fn select_session(&self, session: String, gesture: SelectGesture) {
        let visible = self.visible_session_names();
        self.send(UiIntent::Operate {
            operation: Operation::SelectSession {
                session,
                gesture,
                visible,
            },
        });
    }

    pub fn visible_session_names(&self) -> Vec<String> {
        let marks: std::collections::BTreeSet<String> = self.model.marks.iter().cloned().collect();
        client::tree::rows(
            &self.model.sessions,
            &marks,
            &self.folded_groups,
            &self.model.unseen,
        )
        .tree
        .into_iter()
        .filter(|row| row.session)
        .map(|row| row.name)
        .collect()
    }

    pub fn toggle_group(&mut self, name: &str) {
        if !self.folded_groups.remove(name) {
            self.folded_groups.insert(name.to_string());
        }
    }

    pub fn toggle_header_expanded(&mut self, session: &str) {
        if !self.expanded_headers.remove(session) {
            self.expanded_headers.insert(session.to_string());
        }
    }

    pub fn is_open(&self, key: &str, default_open: bool) -> bool {
        self.fold_overrides
            .get(key)
            .copied()
            .unwrap_or(default_open)
    }

    pub fn toggle_entry(&mut self, key: &str, default_open: bool) {
        let next = !self.is_open(key, default_open);
        self.fold_overrides.insert(key.to_string(), next);
    }

    pub fn follows_window(&self, window: &str) -> bool {
        self.follows.get(window).copied().unwrap_or(true)
    }

    pub fn set_follow(&mut self, window: &str, follows: bool) {
        self.follows.insert(window.to_string(), follows);
        if let Some(&(first, last)) = self.ranges.get(window) {
            self.report_viewport(window, first, last);
        }
    }

    pub fn bottom_window(&mut self, window: &str, tx: &mut Tx) {
        self.follows.insert(window.to_string(), true);
        tx.scroll_to_bottom_instant(scroll_key(window));
        if let Some(&(first, last)) = self.ranges.get(window) {
            let changed = self.views.get(window).is_none_or(|&(_, _, f)| !f);
            self.views.insert(window.to_string(), (first, last, true));
            if changed {
                self.send(UiIntent::Viewport {
                    windows: vec![(window.to_string(), first, last, true)],
                });
            }
        }
    }

    pub fn sticky_target(&self) -> Option<String> {
        self.model
            .sticky
            .clone()
            .or_else(|| self.model.shown.first().cloned())
    }

    pub fn scroll_sticky(&self, pages: i32, tx: &mut Tx) {
        if let Some(target) = self.sticky_target() {
            tx.scroll_page(scroll_key(&target), pages);
        }
    }

    pub fn bottom_sticky(&mut self, tx: &mut Tx) {
        if let Some(target) = self.sticky_target() {
            self.bottom_window(&target, tx);
        }
    }

    /// Reports each shown pane's visible line count and character columns to the client.
    ///
    /// # Invariant
    ///
    /// `measure-mono` sits in a row so its width is the intrinsic advance of ten
    /// monospace glyphs, never the stretched width of the window. Like TUI's
    /// `Panes::rooms`/`Panes::columns`, only shown panes are reported.
    pub fn report_measurements(&self, cx: &Cx<State>) {
        let Some(measure) = cx.layout("measure-mono") else {
            return;
        };
        let advance = (measure[2] / 10.0).max(1.0);
        let line_px = measure[3].max(1.0);
        *self.line_metrics.borrow_mut() = (line_px, advance);
        let windows = self.model.shown.clone();
        let mut rooms: Vec<(String, usize)> = Vec::new();
        let mut columns: Vec<(String, usize)> = Vec::new();
        {
            let mut known = self.measurements.borrow_mut();
            for window in windows {
                let Some(rect) = cx.layout(&format!("body-{window}")) else {
                    continue;
                };
                let room = (rect[3] / line_px).floor().max(1.0) as usize;
                let usable = (rect[2] - 32.0).max(8.0);
                let cols = (usable / advance).floor().max(1.0) as usize;
                if known.get(&window).copied() == Some((room, cols)) {
                    continue;
                }
                known.insert(window.clone(), (room, cols));
                rooms.push((window.clone(), room));
                columns.push((window, cols));
            }
        }

        if !rooms.is_empty() {
            self.send(UiIntent::Room { windows: rooms });
        }
        if !columns.is_empty() {
            self.send(UiIntent::Columns { windows: columns });
        }
    }

    pub fn room(&self, window: &str) -> usize {
        self.measurements
            .borrow()
            .get(window)
            .map(|(room, _)| (*room).max(1))
            .unwrap_or(8)
    }

    /// Reports virtual rows as indexed-history ordinals.
    ///
    /// # Invariant
    ///
    /// Index-zero live entries are a suffix. A following viewport, or one whose
    /// bottom reaches that suffix, uses the one-past bottom so the client clamps
    /// it to the newest indexed row.
    pub fn report_visible(&mut self, window: &str, first: usize, last: usize) -> bool {
        let entries = self.model.entries(window);
        let indexed = entries.partition_point(|entry| entry.index > 0);
        let follows = self.follows_window(window);
        let (first, last) = match indexed == 0 {
            true => (0, 0),
            false if first < indexed => (
                first,
                if follows || last >= indexed {
                    indexed
                } else {
                    last
                },
            ),
            false => (indexed - 1, indexed),
        };
        self.ranges.insert(window.to_string(), (first, last));
        self.report_viewport(window, first, last)
    }

    fn report_viewport(&mut self, window: &str, first: usize, last: usize) -> bool {
        let follows = self.follows_window(window);
        let room = self.room(window);
        let unchanged =
            self.views
                .get(window)
                .is_some_and(|&(old_first, old_last, old_follows)| {
                    old_follows == follows
                        && old_first / room == first / room
                        && old_last / room == last / room
                });
        if unchanged {
            return false;
        }
        self.views
            .insert(window.to_string(), (first, last, follows));
        self.send(UiIntent::Viewport {
            windows: vec![(window.to_string(), first, last, follows)],
        });
        true
    }

    pub fn recall(&mut self, older: bool) {
        if self.history.is_empty() {
            return;
        }
        let pos = match (self.history_pos, older) {
            (None, true) => self.history.len() - 1,
            (None, false) => return,
            (Some(pos), true) => pos.saturating_sub(1),
            (Some(pos), false) => {
                if pos + 1 >= self.history.len() {
                    self.history_pos = None;
                    self.draft.clear();
                    self.completion.close();
                    return;
                }
                pos + 1
            }
        };
        let Some(line) = self.history.get(pos).cloned() else {
            return;
        };
        self.history_pos = Some(pos);
        self.draft.replace_text(line);
        let end = self.draft.text.len();
        self.draft.set_caret(end);
        self.completion.close();
    }

    pub fn paste_from_clipboard(&mut self) {
        let image = client::clipboard::paste_image();
        if let client::clipboard::ImageClipboard::Saved(path) = &image {
            let reference = image_reference(path);
            self.insert_draft_text(&reference);
            return;
        }
        let image_failure = match &image {
            client::clipboard::ImageClipboard::Failed(why) => Some(why.clone()),
            _ => None,
        };
        match client::clipboard::paste() {
            client::clipboard::FromClipboard::Ok(raw) => {
                let clean = client::clipboard::paste_text(&raw);
                self.insert_draft_text(&clean);
            }
            client::clipboard::FromClipboard::Empty => {
                if let Some(why) = image_failure {
                    self.model.note(LineKind::Error, format!("paste: {why}"));
                }
            }
            client::clipboard::FromClipboard::NoTool => self
                .model
                .note(LineKind::Error, "paste: no clipboard tool here"),
            client::clipboard::FromClipboard::Failed(why) => {
                self.model.note(LineKind::Error, format!("paste: {why}"));
            }
        }
    }

    pub fn entry_menu(
        &self,
        key: String,
        default_open: bool,
        foldable: bool,
        copy_text: String,
        anchor: impl Into<rune::PopupAnchor>,
        tx: &mut Tx,
    ) {
        let mut menu = PopupMenu::new().item(PopupItem::new("copy", "Copy text"));
        if foldable {
            menu = menu.item(PopupItem::new("fold", "Expand / collapse"));
        }
        tx.popup_menu(
            menu,
            anchor,
            move |state: &mut State, picked, tx: &mut Tx| match picked {
                Some("copy") => tx.copy(copy_text),
                Some("fold") => state.toggle_entry(&key, default_open),
                _ => {}
            },
        );
    }

    pub fn session_menu(&self, session: String, anchor: impl Into<rune::PopupAnchor>, tx: &mut Tx) {
        let title = session.clone();
        let copy_name = session.clone();
        let menu = PopupMenu::new()
            .item(PopupItem::new("sticky", format!("Make sticky · {title}")))
            .item(PopupItem::new("toggle", "Toggle window"))
            .item(PopupItem::new("bottom", "Scroll to bottom"))
            .separator()
            .item(PopupItem::new("copy", "Copy session name"))
            .item(PopupItem::new("delete", "Delete session"));
        tx.popup_menu(
            menu,
            anchor,
            move |state: &mut State, picked, tx: &mut Tx| {
                let Some(id) = picked else { return };
                match id {
                    "sticky" => {
                        state.send(UiIntent::Operate {
                            operation: Operation::StickySession { session },
                        });
                    }
                    "toggle" => {
                        let shown = state.model.shown.contains(&session);
                        state.send(UiIntent::Operate {
                            operation: Operation::RenderSession {
                                session: session.clone(),
                                show: !shown,
                                solo: false,
                            },
                        });
                    }
                    "bottom" => state.bottom_window(&session, tx),
                    "copy" => tx.copy(copy_name),
                    "delete" => {
                        state.send(UiIntent::Operate {
                            operation: Operation::DeleteSession { session },
                        });
                    }
                    _ => {}
                }
            },
        );
    }
}

pub fn scroll_key(window: &str) -> String {
    format!("scroll-{window}")
}

pub fn image_reference(path: &Path) -> String {
    format!(
        "@{}({}{}/{})",
        protocol::Reference::Multimodal.name(),
        protocol::meta_prefix(),
        protocol::local_machine(),
        path.display()
    )
}

pub fn setup(state: &mut State, waker: rune::Waker) {
    let Some(args) = state.client_args.take() else {
        return;
    };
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
            state.model.status_kind = LineKind::System;
        }
        Err(error) => {
            state.model.ended = Some(format!("{error:#}"));
            state
                .model
                .note(LineKind::Error, format!("client start failed: {error:#}"));
        }
    }
}

pub fn poll(state: &mut State, _: f64, tx: &mut Tx) -> bool {
    state.sync_completion_line();
    // Invariant: every new shown window gets an initial Viewport, even with 0 rows.
    let initial_views: Vec<(String, usize, usize, bool)> = state
        .model
        .shown
        .iter()
        .filter(|window| !state.views.contains_key(*window) && !state.ranges.contains_key(*window))
        .map(|window| {
            let follows = state.follows_window(window);
            (window.clone(), 0, 0, follows)
        })
        .collect();
    if !initial_views.is_empty() {
        for (window, first, last, follows) in &initial_views {
            state
                .views
                .insert(window.clone(), (*first, *last, *follows));
        }
        state.send(UiIntent::Viewport {
            windows: initial_views,
        });
    }
    let mut events = Vec::new();
    if let Some(client) = state.client.as_ref() {
        loop {
            match client.frames.try_recv() {
                Ok(event) => events.push(event),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if state.model.ended.is_none() {
                        state.model.ended = Some("the client pipe closed".to_string());
                        events.push(pipe::Event::Ended("the client pipe closed".to_string()));
                    }
                    break;
                }
            }
        }
    }
    let mut changed = !events.is_empty();
    for event in events {
        match event {
            pipe::Event::Frame(line) => match state.model.apply(&line) {
                Effect::None => {}
                Effect::ViewportInvalidated(window) => {
                    state.views.remove(&window);
                }
                Effect::Draft(text) => {
                    if state.draft.text.is_empty() {
                        state.draft.replace_text(text);
                        let end = state.draft.text.len();
                        state.draft.set_caret(end);
                        state.completion.close();
                    }
                }
                Effect::Completion(completion) => {
                    let line = state.draft.text.clone();
                    let cursor = state.cursor();
                    let update = state.completion.receive_pipe(completion, &line, cursor);
                    state.apply_completion_update(update);
                }
                Effect::RefreshCompletion => state.request_completion(),
                Effect::Evolve(request) => {
                    if !request.client.is_file() {
                        state.model.note(
                            LineKind::Error,
                            format!("staged client {} is gone", request.client.display()),
                        );
                    } else {
                        let restarted = state.client.as_ref().is_some_and(|client| {
                            client.restart_client(request.client, request.server_bin)
                        });
                        if restarted {
                            state.model.windows.clear();
                            state.model.clocks.clear();
                            state.views.clear();
                            state.ranges.clear();
                            state.measurements.borrow_mut().clear();
                            state.follows.clear();
                            state.model.ended = None;
                            state
                                .model
                                .note(LineKind::System, "client evolved".to_string());
                        } else {
                            state.model.note(
                                LineKind::Error,
                                "client exited before evolution could hand over".to_string(),
                            );
                        }
                    }
                }
                Effect::PathChunk {
                    request,
                    data,
                    offset,
                    eof,
                    error,
                } => {
                    state.receive_path_chunk(request, &data, offset, eof, error.as_deref(), tx);
                    changed = true;
                }
                Effect::BadFrame(error) => {
                    state.model.note(
                        LineKind::Error,
                        format!("undecodable client frame: {error}"),
                    );
                }
            },
            pipe::Event::Ended(reason) => {
                state.link_fetcher.cleanup();
                state.model.ended = Some(reason.clone());
                state.model.note(LineKind::Error, reason);
            }
        }
    }
    if state.model.is_running() {
        tx.wake_after(Duration::from_millis(100));
        if state.model.tick(wall_millis()) {
            changed = true;
        }
    } else {
        state.model.now_ms = wall_millis();
    }
    changed
}

pub fn quit(state: &mut State, tx: &mut Tx) {
    state.send(UiIntent::Quit);
    tx.quit();
}

pub fn submit(state: &mut State, tx: &mut Tx) {
    let line = state.draft.text.trim().to_string();
    if line.is_empty() {
        return;
    }
    if state.send(UiIntent::Submit { line: line.clone() }) {
        if state.history.last().map(String::as_str) != Some(line.as_str()) {
            state.history.push(line);
        }
        state.history_pos = None;
        state.draft.clear();
        state.completion.close();
        state.bottom_sticky(tx);
    }
}

pub fn on_key_capture(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.is_command('q') {
        quit(state, tx);
        return true;
    }
    if state.completion.is_open() {
        match event.key {
            Key::Up if !event.mods.shift => {
                move_completion_selection(state, -1, tx);
                return true;
            }
            Key::Down if !event.mods.shift && !event.mods.ctrl => {
                move_completion_selection(state, 1, tx);
                return true;
            }
            Key::Tab if !event.mods.shift => {
                let (line, cursor) = (state.draft.text.clone(), state.cursor());
                let update = state.completion.tab_pipe(&line, cursor);
                state.apply_completion_update(update);
                return true;
            }
            Key::Escape => {
                state.completion.close();
                return true;
            }
            _ => {}
        }
    }
    match event.key {
        Key::Up if event.mods.shift => {
            state.recall(true);
            tx.focus("composer", false);
            true
        }
        Key::Down if event.mods.shift => {
            state.recall(false);
            tx.focus("composer", false);
            true
        }
        Key::Down if event.mods.ctrl => {
            state.bottom_sticky(tx);
            true
        }
        Key::PageUp => {
            state.scroll_sticky(-1, tx);
            true
        }
        Key::PageDown => {
            state.scroll_sticky(1, tx);
            true
        }
        Key::Delete if event.mods.shift && state.draft.text.trim().is_empty() => {
            if let Some(target) = state.model.sticky.clone() {
                state.send(UiIntent::Operate {
                    operation: Operation::DeleteSession { session: target },
                });
                return true;
            }
            false
        }
        _ => false,
    }
}

pub fn on_quit_request(state: &mut State, _tx: &mut Tx) -> rune::QuitResponse {
    state.send(UiIntent::Quit);
    rune::QuitResponse::Quit
}

pub fn completion_physical(state: &mut State, input: &PhysicalInput, tx: &mut Tx) -> bool {
    let PhysicalInput::Key {
        key,
        pressed: true,
        mods,
        ..
    } = input
    else {
        return false;
    };
    match key {
        PhysicalKeyCode::KeyV if (mods.cmd || mods.ctrl) && !mods.alt => {
            state.paste_from_clipboard();
            true
        }
        PhysicalKeyCode::Tab if !mods.shift => {
            let (line, cursor) = (state.draft.text.clone(), state.cursor());
            let update = state.completion.tab_pipe(&line, cursor);
            state.apply_completion_update(update);
            true
        }
        PhysicalKeyCode::ArrowUp if mods.shift => {
            state.recall(true);
            true
        }
        PhysicalKeyCode::ArrowDown if mods.shift => {
            state.recall(false);
            true
        }
        PhysicalKeyCode::ArrowDown if mods.ctrl || mods.cmd => {
            state.bottom_sticky(tx);
            true
        }
        PhysicalKeyCode::ArrowUp if !mods.shift => move_completion_selection(state, -1, tx),
        PhysicalKeyCode::ArrowDown if !mods.shift && !mods.ctrl && !mods.cmd => {
            move_completion_selection(state, 1, tx)
        }
        PhysicalKeyCode::Escape if state.completion.is_open() => {
            state.completion.close();
            true
        }
        _ => false,
    }
}

fn move_completion_selection(state: &mut State, delta: isize, tx: &mut Tx) -> bool {
    if !state.completion.move_selection(delta) {
        return false;
    }
    if let Some(completion) = state.completion.popup() {
        tx.scroll_into_view(format!("completion-item-{}", completion.selected));
    }
    true
}

impl State {
    fn receive_path_chunk(
        &mut self,
        request: u64,
        data: &str,
        next_offset: u64,
        eof: bool,
        error: Option<&str>,
        tx: &mut Tx,
    ) {
        match self
            .link_fetcher
            .receive(request, data, next_offset, eof, error)
        {
            None => {}
            Some(client::link::FetchProgress::Next(intent)) => {
                let _ = self.send(intent);
            }
            Some(client::link::FetchProgress::Open { path, label }) => {
                open_local_path(self, &path, &label, tx);
            }
            Some(client::link::FetchProgress::Failed(reason)) => {
                self.model.note(LineKind::Error, reason);
            }
        }
    }
}

fn open_local_path(state: &mut State, path: &std::path::Path, label: &str, tx: &mut Tx) {
    match tx.open_path(path) {
        Ok(()) => state
            .model
            .note(LineKind::System, format!("opening {label}")),
        Err(error) => state
            .model
            .note(LineKind::Error, format!("open {label}: {error}")),
    }
}

/// Opens a Rune link id (a serialized `LinkTarget`) in the window's machine place.
///
/// # Invariant
///
/// The target comes from semantic `Link.id` data, never from printed text.
pub fn open_link(state: &mut State, window: &str, id: &str, tx: &mut Tx) {
    let Ok(target) = serde_json::from_str::<client::render_wire::LinkTarget>(id) else {
        state.model.note(LineKind::Error, "open link: bad link id");
        return;
    };
    let place = state
        .model
        .sessions
        .iter()
        .find(|row| row.name == window)
        .map(|row| client::link::LinkPlace {
            cwd: row.cwd.clone(),
            remote: row.remote.clone(),
        });
    match client::link::resolve(
        &target,
        place.as_ref(),
        state.server_local,
        &state.local_cwd,
    ) {
        Ok(client::link::ResolvedLink::OpenUrl { url, label }) => match tx.open_url(&url) {
            Ok(()) => state
                .model
                .note(LineKind::System, format!("opening {label}")),
            Err(error) => state
                .model
                .note(LineKind::Error, format!("open {label}: {error}")),
        },
        Ok(client::link::ResolvedLink::OpenPath { path, label }) => {
            open_local_path(state, &path, &label, tx);
        }
        Ok(client::link::ResolvedLink::FetchPath {
            canonical,
            file_name,
            label,
        }) => match state
            .link_fetcher
            .start(canonical.clone(), file_name, &label)
        {
            Ok(intent) => {
                if state.send(intent) {
                    state.model.note(
                        LineKind::System,
                        format!("fetching {label} from {canonical}…"),
                    );
                } else {
                    state.model.note(
                        LineKind::Error,
                        format!("fetch {label}: client pipe is closed"),
                    );
                }
            }
            Err(reason) => state.model.note(LineKind::Error, reason),
        },
        Err(reason) => state
            .model
            .note(LineKind::Error, format!("open link: {reason}")),
    }
}
