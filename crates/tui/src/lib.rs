//! `gongga-tui`: the terminal front-end. See `docs/notes/tui-lib.md`.
//!
//! # Invariant
//!
//! `tui` depends on `client`, never the reverse and never on the command-line
//! program: the command surface and the wire stay usable from a script, and a
//! new command never changes this crate.

mod closing;
mod cover;
mod handoff;
mod input;
mod link;
mod log;
mod panes;
pub mod pipe;
pub mod program;
mod render;
pub mod run;
mod vt_input;

use std::collections::{HashMap, VecDeque};
use std::io::{self, Stdout, Write, stdout};
use std::path::{Path, PathBuf};

use anyhow::Context;
use client::clipboard;
use client::render_wire::UiIntent;
use client::tree;
use crossterm::cursor::Show;
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::ClearType;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui_image::FontSize;
use ratatui_image::picker::{Picker, ProtocolType};

pub use crate::input::{InputLine, apply_completion};
pub use crate::log::Log;
pub use crate::panes::Panes;
pub use client::runtime::Server;

/// The modifiers a terminal forwards with a mouse event, as the wheel's slow
/// gesture.
///
/// # Invariant
///
/// Shift is what a person reaches for and what xterm, and so VS Code's
/// terminal, takes for text selection -- that press never reaches the
/// application -- while Ctrl is what it does forward. The list click spells its
/// own gesture per modifier in [`Tui::handle_mouse`]; this predicate answers
/// only whether the wheel moves one row or three. See `docs/notes/tui-lib.md`.
fn gesture_modifiers() -> KeyModifiers {
    KeyModifiers::SHIFT | KeyModifiers::CONTROL
}

/// Runs the window: its own runtime, because the loop owns every task in it.
pub fn main(args: client::Args) -> anyhow::Result<()> {
    record_panics(&client::client_home_of(&args));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(pipe::run(&args))
}

/// Writes any panic to `<client home>/tui-panic.log`, before the default hook
/// prints it.
///
/// # Invariant
///
/// The terminal this window draws on may be left in raw mode and on the
/// alternate screen by the very panic being reported, so stderr is not a place
/// a person can read afterwards: the message and a backtrace go to a file in
/// the client home, and the previous hook still prints it as before.
fn record_panics(client_home: &std::path::Path) {
    let _ = std::fs::create_dir_all(client_home);
    let path = client_home.join("tui-panic.log");
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let text = format!("{info}\n{}\n", std::backtrace::Backtrace::force_capture());
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            use std::io::Write as _;
            let _ = file.write_all(text.as_bytes());
        }
        previous(info);
    }));
}
// The vocabulary is the command layer's, re-exported so this crate can name it.
pub use client::{
    Completer, Completion, CompletionSession, Layout, LineKind, Listed, QuotaRow, SharedCompleter,
};

/// What Ctrl+C does to the terminal rather than to the conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConsoleAction {
    /// Ctrl+C: put the selected text on the clipboard.
    CopySelection,
}

/// What a vertical arrow asks for: SPEC's four bindings on ↑/↓, told apart.
///
/// # Invariant
///
/// The recall is Shift's, never a bare key, one direction each. A bare ↑ is the
/// line above the caret and nothing else, so on a one-line prompt it is not a key
/// at all -- the last command line is one Shift+↑ away, and never a surprise.
/// Ctrl+↓ is the one arrow that is not the prompt's: SPEC gives it the sticky
/// session. See `docs/notes/tui-lib.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrow {
    /// Shift+↑: the last command line, then the one before it.
    LastCmd,
    /// Shift+↓: the next command line, forward towards the one being typed.
    NextCmd,
    /// Ctrl+↓: the sticky session's newest row.
    Bottom,
    /// A bare ↑/↓: the popup first, then the line above (true) or below.
    Line(bool),
}

/// What the terminal produced: an intent, or its own ask to go round once more.
///
/// # Invariant
///
/// `Recomplete` is not an intent: the completion needs the loop to reach the
/// connection, so it belongs to this crate and never crosses the wire.
/// See `docs/notes/tui-lib.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiEvent {
    Intent(UiIntent),
    Recomplete,
}

/// Which part of the window a pointer landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The session list, which scrolls its own rows.
    List,
    /// The pin column of one session row: the click toggles the session's mark.
    Pin,
    /// The two columns that fold one row of the list away.
    Fold,
    /// One session's top bar: its header rows and the seam under them. A click folds
    /// it, and makes it the sticky session.
    Header,
    /// One session's events.
    Pane,
    /// One session's history outline column.
    Outline,
    /// The way back to the newest outline node, drawn over the outline's last row.
    OutlineBottom,
    /// The way back to the newest row, drawn over a pane's last row.
    Bottom,
    /// The way back to the newest row of a pane's streaming reservation.
    StreamBottom,
}

/// What a pointer landed on: the session it names, and which part it hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub name: String,
    pub part: Part,
}

/// One cell of a window's rows, as the log counts them.
struct PaneCell {
    /// The session whose window holds the cell.
    name: String,
    /// The window's log width: one column short of the drawn one.
    width: usize,
    /// The rows the window shows.
    height: usize,
    /// The virtual row the window starts at: a screen row is `top - offset`.
    scroll: i64,
    /// The cell's row inside the scrollable history.
    row: usize,
    /// Whether the cell belongs to the streaming tail or its overlay, rule included.
    in_stream: bool,
    /// The cell's content row inside the streaming tail (`None` on its rule row).
    tail_row: Option<usize>,
    /// Content rows the streaming tail occupies, without its rule.
    tail_height: usize,
    /// The cell's column inside the window, for the margin a box leaves each side.
    column: usize,
}

/// The topmost expanded streaming overlay covering this cell.
///
/// # Invariant
///
/// `slots` is in draw order with the command pane last; reverse order is front to
/// back, so a hit on overlapping overlays picks the one drawn on top.
fn stream_overlay_in(slots: &[render::Slot], column: u16, row: u16) -> Option<(&str, Rect)> {
    slots
        .iter()
        .rev()
        .filter_map(|slot| slot.stream_overlay.map(|rect| (slot.name.as_str(), rect)))
        .find(|(_, rect)| render::covers(rect, column, row))
}

/// Everything the renderer reads, separate from the terminal it draws to.
pub struct Screen {
    /// Present until the first input; taking it releases the decoded pixels.
    cover: Option<cover::Cover>,
    /// The windows the events area is split into: a frame may not walk their logs.
    pub panes: Panes,
    pub completion: CompletionSession,
    pub input: InputLine,
    pub status: String,
    /// What kind of thing the status line is saying, for its colour.
    pub status_kind: LineKind,
    /// The header's own / not own words, spelled by a client over the pipe.
    pub server_text: Option<String>,
    pub placeholder: String,
    /// The session the sticky `session` argument names: what the keys scroll
    /// and what a click sets.
    pub sticky_session: Option<String>,
}

impl Screen {
    /// Ends the cover and says whether it was showing.
    fn dismiss_cover(&mut self) -> bool {
        self.cover.take().is_some()
    }

    /// A note about this front-end, on the status line.
    ///
    /// # Invariant
    ///
    /// The status line shows the newest and replaces the one before it. Neither is
    /// a session's lines: "nothing is listening" is not something a session said.
    /// See `docs/notes/tui-lib.md`.
    pub fn note(&mut self, kind: LineKind, text: impl Into<String>) {
        self.status_kind = kind;
        self.status = text.into();
    }

    /// Puts text into the input line, the way a paste does.
    ///
    /// # Invariant
    ///
    /// The popup is closed first: it was about the token before the paste, not
    /// about what the pasted text means now. The text goes in whole, never key by
    /// key, so a newline inside it cannot press Enter.
    pub fn insert_paste(&mut self, text: &str) {
        self.completion.close();
        self.input.insert_str(text);
    }

    /// Positive scrolls into the past, negative towards the newest line, on the
    /// sticky session -- which is SPEC's rule.
    pub fn scroll_by(&mut self, rows: i64) {
        let Some(target) = self.sticky_session.clone() else {
            return;
        };
        self.panes.scroll_by(&target, rows);
    }

    /// Ctrl+Down: back to the newest line, which is where a window starts.
    pub fn scroll_to_bottom(&mut self) {
        let Some(target) = self.sticky_session.clone() else {
            return;
        };
        self.panes.pin(&target);
    }

    /// The panes as a terminal this size lays them out, in its row numbers.
    fn layout_slots(
        &mut self,
        width: u16,
        height: u16,
    ) -> (Vec<render::Slot>, Rect, Option<render::Slot>) {
        let area = Rect::new(0, 0, width, height);
        let input = render::input_rows(self.input.text(), width, height);
        let chrome = self.panes.chrome(width.saturating_sub(1).max(1) as usize);
        let chunks = render::areas(area, input, chrome);
        let (list, panes) = render::body(chunks[1], &self.panes);
        let slots = render::pane_slots(panes, &self.panes, self.sticky_session.as_deref()).0;
        let command = self.panes.command().map(|pane| render::Slot {
            name: pane.name.clone(),
            frame: None,
            header: None,
            rule: None,
            body: chunks[3],
            header_overlay: None,
            stream_overlay: render::command_stream_overlay(&self.panes, chunks[1].y, chunks[3]),
            outline: None,
            note: None,
        });
        (slots, list, command)
    }

    /// The completion popup's rect for this terminal size, if one is drawn.
    fn completion_rect(&mut self, width: u16, height: u16) -> Option<Rect> {
        let area = Rect::new(0, 0, width, height);
        let input = render::input_rows(self.input.text(), width, height);
        let chrome = self.panes.chrome(width.saturating_sub(1).max(1) as usize);
        let chunks = render::areas(area, input, chrome);
        render::completion_rect(&self, area, chunks[4])
    }

    fn in_header_overlay(&mut self, width: u16, height: u16, column: u16, row: u16) -> bool {
        self.hit_slots(width, height).iter().any(|slot| {
            slot.header_overlay
                .is_some_and(|rect| render::covers(&rect, column, row))
        })
    }

    /// The shown panes, without the command area's separate row.
    fn slots(&mut self, width: u16, height: u16) -> Vec<render::Slot> {
        self.layout_slots(width, height).0
    }

    /// Every pane a pointer can address, including the command area.
    fn hit_slots(&mut self, width: u16, height: u16) -> Vec<render::Slot> {
        let (mut slots, _, command) = self.layout_slots(width, height);
        if let Some(command) = command {
            slots.push(command);
        }
        slots
    }

    /// Where a pane's rows come from and how far it is scrolled.
    fn pane_at(&self, name: &str) -> Option<(String, i64)> {
        let pane = self.panes.get(name)?;
        Some((pane.name.clone(), pane.offset))
    }

    /// The pane covering this cell, which is where the wheel landed.
    pub fn pane_at_row(
        &mut self,
        width: u16,
        height: u16,
        column: u16,
        row: u16,
    ) -> Option<String> {
        if self
            .completion_rect(width, height)
            .is_some_and(|rect| render::covers(&rect, column, row))
        {
            return None;
        }
        let slots = self.hit_slots(width, height);
        if let Some((name, _)) = stream_overlay_in(&slots, column, row) {
            return Some(name.to_string());
        }
        render::pane_at(&slots, column, row).map(str::to_string)
    }

    /// What a click on an outline row asks: `(window, index, marked, mark column)`.
    pub fn outline_click(
        &mut self,
        width: u16,
        height: u16,
        column: u16,
        row: u16,
    ) -> Option<(String, i64, bool, bool)> {
        let (slots, _, _) = self.layout_slots(width, height);
        render::outline_click(&slots, &self.panes, column, row)
    }

    /// The session a click on `row` names, from the list, a pane, or a group.
    pub fn session_at_row(
        &mut self,
        width: u16,
        height: u16,
        column: u16,
        row: u16,
    ) -> Option<Hit> {
        // The completion popup is modal to the pointer: nothing beneath it answers.
        if self
            .completion_rect(width, height)
            .is_some_and(|rect| render::covers(&rect, column, row))
        {
            return None;
        }
        let (mut slots, list, command) = self.layout_slots(width, height);
        if let Some(command) = command {
            slots.push(command);
        }
        // Overlays answer before anything drawn beneath them.
        if let Some((name, rect)) =
            stream_overlay_in(&slots, column, row).map(|(n, r)| (n.to_string(), r))
        {
            let width = rect.width.saturating_sub(1).max(1) as usize;
            let content_height = (rect.height - 1) as usize;
            if self.panes.streaming_scrolled(&name, width, content_height)
                && render::bottom_rect(rect).is_some_and(|hint| render::covers(&hint, column, row))
            {
                return Some(Hit {
                    name,
                    part: Part::StreamBottom,
                });
            }
            return Some(Hit {
                name,
                part: Part::Pane,
            });
        }
        if let Some(name) = slots
            .iter()
            .find(|slot| {
                slot.header_overlay
                    .is_some_and(|rect| render::covers(&rect, column, row))
            })
            .map(|slot| slot.name.clone())
        {
            return Some(Hit {
                name,
                part: Part::Header,
            });
        }
        // The hint answers before the row it covers, the list's included.
        if let Some(target) = render::bottom_at(&slots, list, &mut self.panes, column, row) {
            let (name, part) = match target {
                render::BottomTarget::History(name) => (name, Part::Bottom),
                render::BottomTarget::Streaming(name) => (name, Part::StreamBottom),
                render::BottomTarget::Outline(name) => (name, Part::OutlineBottom),
            };
            return Some(Hit { name, part });
        }
        if let Some(hit) = render::list_at(list, &self.panes, column, row) {
            // The pin toggles the mark, the fold target folds; the name beside
            // them does what a name does.
            let part = match (hit.pin, hit.fold) {
                (true, _) => Part::Pin,
                (false, true) => Part::Fold,
                (false, false) => Part::List,
            };
            return Some(Hit {
                name: hit.name,
                part,
            });
        }
        if let Some(name) = render::header_at(&slots, column, row) {
            return Some(Hit {
                name: name.to_string(),
                part: Part::Header,
            });
        }
        if let Some(name) = render::outline_at(&slots, column, row) {
            return Some(Hit {
                name: name.to_string(),
                part: Part::Outline,
            });
        }
        render::pane_at(&slots, column, row).map(|name| Hit {
            name: name.to_string(),
            part: Part::Pane,
        })
    }

    /// The item under this cell of a window, as the key a press toggles.
    ///
    /// # Invariant
    ///
    /// It reads the rows the frame drew: the slot gives the cell's row inside the
    /// window, and the log answers which block that row belongs to -- counting the
    /// fold, so a press on a summary line toggles the item it summarises.
    pub fn item_at(
        &mut self,
        width: u16,
        height: u16,
        column: u16,
        row: u16,
    ) -> Option<crate::log::BlockId> {
        let cell = self.cell_at(width, height, column, row)?;
        if cell.in_stream {
            let row = cell.tail_row?;
            self.panes.streaming_block_at(
                &cell.name,
                cell.width,
                cell.tail_height,
                row,
                cell.column,
            )
        } else {
            self.panes.block_at(
                &cell.name,
                cell.width,
                cell.height,
                cell.scroll,
                cell.row,
                cell.column,
            )
        }
    }

    /// The code block whose copy button covers this cell of a window.
    pub fn code_block_at(
        &mut self,
        width: u16,
        height: u16,
        column: u16,
        row: u16,
    ) -> Option<String> {
        let cell = self.cell_at(width, height, column, row)?;
        if cell.in_stream {
            let row = cell.tail_row?;
            self.panes.streaming_code_block_at(
                &cell.name,
                cell.width,
                cell.tail_height,
                row,
                cell.column,
            )
        } else {
            self.panes.code_block_at(
                &cell.name,
                cell.width,
                cell.height,
                cell.scroll,
                cell.row,
                cell.column,
            )
        }
    }

    /// The window and raw link target whose glyph covers this cell.
    pub fn link_at(
        &mut self,
        width: u16,
        height: u16,
        column: u16,
        row: u16,
    ) -> Option<(String, link::LinkTarget)> {
        let cell = self.cell_at(width, height, column, row)?;
        let target = if cell.in_stream {
            self.panes.streaming_link_at(
                &cell.name,
                cell.width,
                cell.tail_height,
                cell.tail_row?,
                cell.column,
            )
        } else {
            self.panes.link_at(
                &cell.name,
                cell.width,
                cell.height,
                cell.scroll,
                cell.row,
                cell.column,
            )
        }?;
        Some((cell.name, target))
    }

    /// The opened block holding this cell, which is what a wheel there scrolls.
    ///
    /// # Invariant
    ///
    /// Only a box's own content answers. A box's rules and its margin, and every
    /// row of any other block, are the pane's. See [`Log::box_at`].
    fn box_at(
        &mut self,
        width: u16,
        height: u16,
        column: u16,
        row: u16,
    ) -> Option<(crate::log::BlockId, usize)> {
        let cell = self.cell_at(width, height, column, row)?;
        if cell.in_stream {
            let row = cell.tail_row?;
            self.panes
                .streaming_box_at(&cell.name, cell.width, cell.tail_height, row, cell.column)
        } else {
            self.panes.box_at(
                &cell.name,
                cell.width,
                cell.height,
                cell.scroll,
                cell.row,
                cell.column,
            )
        }
    }

    /// One cell of a window, in the terms the log answers in: what a press and a
    /// wheel ask about.
    ///
    /// # Invariant
    ///
    /// The width is one column short, as the renderer measures, and the row is
    /// counted from the window's first: the same numbers the frame was drawn with,
    /// so a hit cannot land on a row the frame drew something else on.
    ///
    /// # Invariant
    ///
    /// Overlays answer before the base pane, and a rule row never maps to a hidden
    /// history row: a cell no visible widget drew has no item underneath it.
    fn cell_at(&mut self, width: u16, height: u16, column: u16, row: u16) -> Option<PaneCell> {
        if self
            .completion_rect(width, height)
            .is_some_and(|rect| render::covers(&rect, column, row))
        {
            return None;
        }
        let slots = self.hit_slots(width, height);
        if let Some((name, rect)) = stream_overlay_in(&slots, column, row) {
            let name = name.to_string();
            let log_width = rect.width.saturating_sub(1).max(1) as usize;
            let tail_height = rect.height.saturating_sub(1) as usize;
            let local = (row - rect.y) as usize;
            return Some(PaneCell {
                name: name.clone(),
                width: log_width,
                height: 0,
                scroll: self.panes.get(&name).map(|p| p.offset).unwrap_or(0),
                row: 0,
                in_stream: true,
                // A row of the box's own top rule is no content row; the subtraction
                // must happen only when the row is one.
                tail_row: (local > 0 && local <= tail_height).then(|| local - 1),
                tail_height,
                column: (column - rect.x) as usize,
            });
        }
        let slot = slots.iter().find(|slot| {
            render::covers(&slot.body, column, row)
                && !slot
                    .header_overlay
                    .is_some_and(|rect| render::covers(&rect, column, row))
        })?;
        let body = slot.body;
        let width = body.width.saturating_sub(1).max(1) as usize;
        let height = body.height.max(1) as usize;
        let scroll = self
            .panes
            .get(&slot.name)
            .map(|pane| pane.offset)
            .unwrap_or(0);
        let split = self.panes.split(&slot.name, width, height, scroll);
        let local = (row - body.y) as usize;
        let in_stream = local >= split.history_height;
        let tail_local = local.saturating_sub(split.history_height);
        let tail_row = (in_stream
            && !(split.separator && tail_local == 0)
            && tail_local < split.tail_height + usize::from(split.separator))
        .then(|| tail_local - usize::from(split.separator && tail_local > 0));
        Some(PaneCell {
            name: slot.name.clone(),
            width,
            height: split.history_height,
            scroll,
            row: local.min(split.history_height.saturating_sub(1)),
            in_stream,
            tail_row,
            tail_height: split.tail_height,
            column: (column - body.x) as usize,
        })
    }

    /// The session whose streaming tail or overlay contains this cell.
    fn streaming_at(&mut self, width: u16, height: u16, column: u16, row: u16) -> Option<String> {
        self.cell_at(width, height, column, row)
            .filter(|cell| cell.in_stream)
            .map(|cell| cell.name)
    }

    /// Scrolls one pane: the wheel reads what the pointer is over, not the keys'.
    pub fn scroll_pane(&mut self, name: &str, rows: i64) {
        self.panes.scroll_by(name, rows);
    }

    /// Scrolls the widget under a pointer, never handing its wheel to the other one.
    ///
    /// # Invariant
    ///
    /// History and streaming own disjoint rectangles and disjoint offsets. Reaching
    /// either widget's scroll bound consumes the gesture instead of passing it to the
    /// other widget. A box's margin and rules scroll that same widget.
    pub fn scroll_at(&mut self, width: u16, height: u16, column: u16, row: u16, rows: i64) -> bool {
        let Some(hit) = self.session_at_row(width, height, column, row) else {
            return false;
        };
        if hit.part == Part::Pane
            && let Some(cell) = self.cell_at(width, height, column, row)
            && cell.in_stream
        {
            self.panes
                .scroll_streaming(&cell.name, cell.width, rows, cell.tail_height);
            return true;
        }
        if self.in_header_overlay(width, height, column, row) {
            return true;
        }
        if hit.part == Part::Pane
            && let Some((at, body)) = self.box_at(width, height, column, row)
            && self.panes.scroll_block(at, rows, body)
        {
            return true;
        }

        // The list is its own scroll -- SPEC gives it one -- and the empty name
        // it is filed under is the pane, not a session.
        match hit.part {
            Part::List | Part::Pin | Part::Fold => self.panes.scroll_list_by(rows),
            Part::Outline | Part::OutlineBottom => {
                self.panes.outline_scroll_by(&hit.name, rows);
            }
            _ => self.scroll_pane(&hit.name, rows),
        }
        true
    }

    /// Every row the panes show, top to bottom, in the order the frame draws them.
    ///
    /// # Invariant
    ///
    /// This is the layout `draw` uses, so a copy takes exactly what was on the
    /// screen and nothing that was not.
    pub fn visible_rows(&mut self, width: u16, height: u16) -> Vec<String> {
        let (slots, _, command) = self.layout_slots(width, height);
        // Each pane's own columns: the window's width would copy a wrap the
        // frame never drew.
        let mut shapes: Vec<(String, u16, u16)> = slots
            .into_iter()
            .map(|slot| (slot.name, slot.body.width, slot.body.height))
            .collect();
        if let Some(slot) = command {
            shapes.push((slot.name, slot.body.width, slot.body.height));
        }
        let mut rows = Vec::new();
        for (name, pane_width, pane_height) in shapes {
            // One column short, as the renderer measures.
            let log_width = pane_width.saturating_sub(1).max(1) as usize;
            rows.extend(self.rows_of(&name, log_width, (pane_height as usize).max(1)));
        }
        rows
    }

    /// The rows one pane shows, borrowed for no longer than the copy needs them.
    fn rows_of(&mut self, name: &str, width: usize, height: usize) -> Vec<String> {
        let Some((name, scroll)) = self.pane_at(name) else {
            return Vec::new();
        };
        let split = self.panes.split(&name, width, height, scroll);
        split
            .history
            .rows
            .iter()
            .chain(split.tail.rows.iter())
            .map(|(_, row, _)| row.text().to_string())
            .collect()
    }

    /// The rows the sticky session gets in a frame this size: what a page means.
    pub fn page_height(&mut self, width: u16, height: u16) -> usize {
        let Some(name) = self.sticky_session.clone() else {
            return 1;
        };
        let Some(slot) = self
            .slots(width, height)
            .into_iter()
            .find(|slot| slot.name == name)
        else {
            return 1;
        };
        let width = slot.body.width.saturating_sub(1).max(1) as usize;
        let height = slot.body.height as usize;
        let scroll = self.panes.get(&name).map(|pane| pane.offset).unwrap_or(0);
        self.panes
            .split(&name, width, height, scroll)
            .history_height
            .max(1)
    }
}

/// One running call's clock: when the server started it, and the words last drawn.
///
/// # Invariant
///
/// The start is the server's, as `ToolCallEvent.started_at` carried it; `0` means no
/// start was kept, and the moment this window learned of the call is then the
/// earliest instant it can honestly claim. `drawn` is what the row already says, so
/// a tick that changes nothing writes nothing. See `docs/notes/tui-lib.md`.
struct RunClock {
    /// The window whose result row shows it: deleting that window drops its clocks.
    window: String,
    /// Milliseconds since the epoch.
    started_ms: i64,
    /// The duration the block was last given.
    drawn: String,
}

/// The spinner's cycle, advanced by the same tick that updates elapsed time.
const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// This machine's clock, in milliseconds since the epoch.
///
/// # Invariant
///
/// The same clock the server stated a call's start on, so the difference between the
/// two is a duration rather than a difference between two machines.
fn wall_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// One R3 download writing sequential chunks into its own snapshot file.
///
/// # Invariant
///
/// At most one chunk of a given `request` is in flight; `offset` is the byte
/// position the next chunk must follow immediately.
pub(crate) struct OpenFinished {
    pub(crate) label: String,
    pub(crate) result: io::Result<()>,
}

pub struct Tui {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    /// What the backend was last told, so only the cover transition changes it.
    cursor_hidden: bool,
    screen: Screen,
    completer: SharedCompleter,
    history: Vec<String>,
    history_pos: Option<usize>,
    /// The one reader of terminal events, opened for this platform.
    input: vt_input::Input,
    /// Whether mouse capture is on, so the toggle knows what to flip.
    restored: bool,
    /// The terminal geometry a cover successor inherits instead of querying again.
    cover_picker: Option<Picker>,
    /// Whether anything changed since the last frame. Every mutation sets it.
    dirty: bool,
    /// The console's own paste gesture, off for this window's life. Held, never
    /// read: dropping it is what puts the mode back.
    #[allow(dead_code)]
    quick_edit: QuickEdit,
    /// Every event the terminal sent, when `GONGGA_TUI_DEBUG_KEYS` names a file.
    ///
    /// # Invariant
    ///
    /// A diagnostic, not a feature: off unless the variable is set, and it writes
    /// what arrived rather than what this window made of it.
    key_log: Option<std::fs::File>,
    /// The input as the last frame saw it: typing may have put console ink on
    /// the row.
    input_seen: Option<(usize, usize)>,
    /// A click on a session, as the command line it asks for, waiting for the loop
    /// to take it. See `docs/notes/tui-lib.md`.
    clicked: Option<client::protocol::Operation>,
    /// Whether a path on the server's own machine is also this process's machine.
    server_local: bool,
    local_cwd: PathBuf,
    links_live: bool,
    open_sender: Option<tokio::sync::mpsc::UnboundedSender<OpenFinished>>,
    queued_intents: VecDeque<UiIntent>,
    link_fetcher: client::link::SnapshotFetcher,
    last_link: Option<(String, link::LinkTarget)>,
    /// The input box as the last frame drew it: a click has to find it.
    input_area: Rect,
    /// Where a drag began, while the button is still down.
    dragging: Option<usize>,
    /// The window a note about this front-end is written down in.
    ///
    /// # Invariant
    ///
    /// The command window's own name, off the layout, so a note and the row it
    /// explains share one journal: the server decides that name (a session may take
    /// `cmd`), so the link's answer is the only one that can be right.
    /// See `docs/notes/client-store.md`.
    note_window: String,
    /// Whether the words this window completes with live in another process.
    ///
    /// # Invariant
    ///
    /// Set by [`Tui::for_pipe`]: a pipe window has no vocabulary of its own, so it
    /// asks its client for items and never answers itself. A window that
    /// answers itself — a test — leaves it false and keeps the local completer.
    asks_client: bool,
    /// The rows each pane could draw when they were last reported to the client.
    ///
    /// # Invariant
    ///
    /// A report is a change, not a frame: the client sizes one page of the past by
    /// these rows, and a height that has not moved is a page already sized.
    rooms: Vec<(String, usize)>,
    columns: Vec<(String, usize)>,
    /// What each window's viewport last showed, in objects counted in its run.
    viewed: Vec<(String, usize, usize, bool)>,
    /// The calls still running, by the key their own block was opened under.
    ///
    /// # Invariant
    ///
    /// Only calls with no verdict: a result's last chunk takes its call's clock out,
    /// and an empty map is what says this window needs no frame it was not sent.
    running: HashMap<String, RunClock>,
}

/// A vocabulary with no words: a pipe window asks its client for items.
struct EmptyCompleter;

impl Completer for EmptyCompleter {
    fn complete(&self, _line: &str, _cursor: usize) -> client::Offered {
        client::Offered::default()
    }
}

/// The terminal's own answer about the pictures it can be drawn with.
///
/// # Invariant
///
/// The environment decides first: it is the only evidence that describes the terminal
/// and not the pty under it, and the query adds what the environment leaves unnamed.
/// The measured cell is kept whatever the protocol becomes -- `Cover::rect` counts the
/// picture in cells from it. See `docs/notes/tui-cover.md`.
fn picker() -> Picker {
    let queried = Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks());
    let pictured = named_protocol()
        .or_else(|| answered_pictures(&queried))
        .unwrap_or(ProtocolType::Halfblocks);
    if cell_shaped(queried.font_size()) {
        let mut picker = queried;
        picker.set_protocol_type(pictured);
        return picker;
    }
    let mut fallback = Picker::halfblocks();
    fallback.set_protocol_type(pictured);
    fallback
}

/// The protocol this environment names, including the ones that name cells only.
///
/// # Invariant
///
/// A name is the only evidence that describes the terminal rather than the pty under
/// it, so a named protocol is taken before the query is even consulted. Every row and
/// the reason for it are in `docs/notes/tui-cover.md`.
fn named_protocol() -> Option<ProtocolType> {
    named_protocol_where(|name| std::env::var(name).ok())
}

/// The same table read through `get`, so a test can hand it its own environment.
///
/// # Invariant
///
/// Ported from `supports-terminal-graphics`, with its `vscode` row changed: that row
/// says sixel from 1.80, and this terminal answers sixel and paints none. Terms are
/// lowercase, as that library reads them.
fn named_protocol_where(get: impl Fn(&str) -> Option<String>) -> Option<ProtocolType> {
    let value = |name: &str| get(name).unwrap_or_default().to_lowercase();
    let term = value("TERM");
    let program = value("TERM_PROGRAM");
    // Shells that draw their terminal in a DOM: cells, and no picture of their own.
    if matches!(
        program.as_str(),
        "vscode" | "tabby" | "hyper" | "bobcat" | "apple_terminal"
    ) {
        return Some(ProtocolType::Halfblocks);
    }
    let wezterm = get("WEZTERM_PANE").is_some()
        || get("WEZTERM_UNIX_SOCKET").is_some()
        || program == "wezterm"
        || value("LC_TERMINAL") == "wezterm";
    if wezterm
        || get("KITTY_WINDOW_ID").is_some()
        || get("KITTY_PID").is_some()
        || get("GHOSTTY_RESOURCES_DIR").is_some()
        || matches!(
            program.as_str(),
            "kitty" | "ghostty" | "rio" | "warpterminal"
        )
        || term.contains("kitty")
        || term == "xterm-ghostty"
    {
        return Some(ProtocolType::Kitty);
    }
    if matches!(program.as_str(), "iterm.app" | "mintty") || value("LC_TERMINAL") == "iterm2" {
        return Some(ProtocolType::Iterm2);
    }
    if get("KONSOLE_VERSION").is_some_and(|version| !version.is_empty())
        || term.starts_with("mlterm")
    {
        return Some(ProtocolType::Sixel);
    }
    // Sixel reached Windows Terminal in 1.22; before that it paints none of it.
    if program == "windows_terminal" {
        let after = at_least(&value("TERM_PROGRAM_VERSION"), 1, 22);
        return Some(match after {
            true => ProtocolType::Sixel,
            false => ProtocolType::Halfblocks,
        });
    }
    None
}

/// Whether a `major.minor.patch` string names a version at least `major.minor`.
fn at_least(version: &str, major: u32, minor: u32) -> bool {
    let mut parts = version
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0));
    match (parts.next(), parts.next()) {
        (Some(found_major), Some(found_minor)) => (found_major, found_minor) >= (major, minor),
        _ => false,
    }
}

/// The protocol the terminal's own answer named, where that answer can be believed.
///
/// # Invariant
///
/// Sixel and kitty are answers to a question, and the names that lie about them are
/// settled before this runs. iTerm2 is only a variable the crate read, so it is never
/// taken here: the table is the one place a name decides.
fn answered_pictures(queried: &Picker) -> Option<ProtocolType> {
    match queried.protocol_type() {
        ProtocolType::Halfblocks | ProtocolType::Iterm2 => None,
        other => Some(other),
    }
}

/// Whether this measures a character cell: a few pixels across, about twice as tall.
fn cell_shaped(size: FontSize) -> bool {
    (1..=32).contains(&size.width) && (1..=64).contains(&size.height) && size.height >= size.width
}

/// The console's own QuickEdit, off for as long as this window is up.
///
/// # Invariant
///
/// With QuickEdit on, a right-click puts the clipboard into the console's input
/// stream, where a line break arrives as the operator's `Enter`. Turning the mode
/// off is not a heuristic: the console stops delivering that gesture at all. See
/// `docs/notes/tui-paste.md`.
#[cfg(windows)]
struct QuickEdit(Option<u32>);

#[cfg(windows)]
impl QuickEdit {
    /// Clears the mode, keeping the word it replaced so it can be put back.
    fn off() -> Self {
        use windows_sys::Win32::System::Console::{
            ENABLE_EXTENDED_FLAGS, ENABLE_QUICK_EDIT_MODE, GetConsoleMode, GetStdHandle,
            STD_INPUT_HANDLE, SetConsoleMode,
        };
        // SAFETY: `GetStdHandle` takes a constant; the mode calls take its handle and a
        // word this function owns.
        unsafe {
            let handle = GetStdHandle(STD_INPUT_HANDLE);
            if handle.is_null() || handle == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
                return Self(None);
            }
            let mut mode = 0u32;
            if GetConsoleMode(handle, &mut mode) == 0 {
                return Self(None);
            }
            let quiet = (mode & !ENABLE_QUICK_EDIT_MODE) | ENABLE_EXTENDED_FLAGS;
            if SetConsoleMode(handle, quiet) == 0 {
                return Self(None);
            }
            Self(Some(mode))
        }
    }
}

#[cfg(windows)]
impl Drop for QuickEdit {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode};
        let Some(mode) = self.0 else {
            return;
        };
        // SAFETY: the same handle `off` changed, put back to the word it held.
        unsafe {
            let handle = GetStdHandle(STD_INPUT_HANDLE);
            if !handle.is_null() {
                SetConsoleMode(handle, mode);
            }
        }
    }
}

/// QuickEdit is a Windows console mode; elsewhere there is nothing to turn off.
#[cfg(not(windows))]
struct QuickEdit;

#[cfg(not(windows))]
impl QuickEdit {
    fn off() -> Self {
        Self
    }
}

impl Tui {
    /// A window that only draws: the client keeps the records and the words.
    pub fn for_pipe(cover: bool) -> anyhow::Result<Self> {
        let mut window = Self::assemble(cover)?;
        window.asks_client = true;
        Ok(window)
    }

    fn assemble(cover: bool) -> anyhow::Result<Self> {
        enable_raw_mode().context("enabling raw mode")?;
        // Before the window draws a prompt the console could paste into.
        let quick_edit = QuickEdit::off();
        // Before the alternate screen: the platform's thread must find it here.
        let watched = closing::watch();
        let initialized = (|| {
            let mut out = stdout();
            // Capture makes the wheel a scroll key; Alt+M gives it back. Bracketed
            // paste makes a paste arrive as one string.
            if crate::handoff::attached() {
                execute!(out, EnableMouseCapture, EnableBracketedPaste)
                    .context("attaching to alternate screen")?;
            } else {
                execute!(
                    out,
                    EnterAlternateScreen,
                    EnableMouseCapture,
                    EnableBracketedPaste
                )
                .context("entering alternate screen")?;
            }
            // Keys from here on carry their modifiers. See `docs/notes/tui-paste.md`.
            vt_input::request_win32_input(&mut out)?;
            let mut terminal = Terminal::new(CrosstermBackend::new(out))?;
            // A blank cell is never written to, so a dead process's last frame stays.
            terminal.clear().context("clearing the alternate screen")?;
            // Asked once, before the event stream takes the stdin the answer arrives on.
            let cover_picker = if cover {
                Some(if crate::handoff::attached() {
                    crate::handoff::terminal_picker()?
                } else {
                    picker()
                })
            } else {
                None
            };
            let cover = cover_picker
                .as_ref()
                .map(|picker| {
                    cover::Cover::new(picker.clone()).context("decoding the embedded cover")
                })
                .transpose()?;
            anyhow::Ok((terminal, cover, cover_picker))
        })();
        let (terminal, cover, cover_picker) = match initialized {
            Ok(initialized) => initialized,
            Err(error) => {
                let _ = restore_terminal(&mut stdout());
                return Err(error);
            }
        };
        let local_cwd = std::env::current_dir().unwrap_or_default();
        let mut window = Self {
            terminal,
            cursor_hidden: false,
            screen: Screen {
                cover,
                panes: Panes::new(),
                completion: CompletionSession::default(),
                input: InputLine::default(),
                status: "connecting".to_string(),
                status_kind: LineKind::System,
                server_text: None,
                placeholder: "message the agent, or / for a command (Tab completes)".to_string(),
                sticky_session: None,
            },
            completer: std::sync::Arc::new(EmptyCompleter),
            history: Vec::new(),
            history_pos: None,
            input_seen: None,
            clicked: None,
            server_local: true,
            link_fetcher: client::link::SnapshotFetcher::new(&local_cwd, "tui"),
            local_cwd,
            links_live: false,
            open_sender: None,
            queued_intents: VecDeque::new(),
            last_link: None,
            input_area: Rect::default(),
            dragging: None,
            note_window: client::COMMAND_WINDOW.to_string(),
            asks_client: false,
            rooms: Vec::new(),
            columns: Vec::new(),
            viewed: Vec::new(),
            running: HashMap::new(),
            input: vt_input::Input::open()?,
            restored: false,
            cover_picker,
            // The first frame has to happen even though nothing has changed.
            dirty: true,
            key_log: std::env::var("GONGGA_TUI_DEBUG_KEYS")
                .ok()
                .and_then(|path| {
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)
                        .ok()
                }),
            quick_edit,
        };
        // Said once: a window that cannot hear the console closing leaves
        // it in raw mode when it goes.
        if !watched {
            window.say(
                LineKind::Error,
                "no console handler: a window closed from outside will not be seen",
            );
        }
        // Dialing can win the first select, so the cover cannot wait for next_event.
        window.draw()?;
        Ok(window)
    }

    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    /// Sets the status text, asking for a frame only when it actually changed.
    ///
    /// # Invariant
    ///
    /// What the window said it is doing is what a reader compares a later silence
    /// with. Unchanged text draws nothing, so a refresh that says the same thing
    /// costs no frame.
    pub fn set_status(&mut self, status: impl Into<String>) {
        let status = status.into();
        if status != self.screen.status {
            self.screen.status = status;
            self.dirty = true;
        }
    }

    /// The header's words, spelled by the client rather than a local `Server`.
    pub fn set_server_text(&mut self, label: Option<String>) {
        if self.screen.server_text != label {
            self.screen.server_text = label;
            self.dirty = true;
        }
    }

    /// Makes the next frame report the pane geometry again.
    ///
    /// # Invariant
    ///
    /// Viewport, room, and column facts belong to one client's window state. A
    /// reconnect, a client evolve, and the client cleared of its windows are three
    /// moments where that state starts over, so the front-end must not dedupe the
    /// first report against a cache that described the state before.
    pub(crate) fn reset_client_geometry(&mut self) {
        self.viewed.clear();
        self.rooms.clear();
        self.columns.clear();
    }

    /// Invalidates viewport ordinals after the client changes the held interval.
    pub(crate) fn reset_viewport(&mut self) {
        self.viewed.clear();
    }

    /// Candidates the client computed from its own catalog.
    ///
    /// # Invariant
    ///
    /// A Tab pressed before the answer arrived is spent here, on the first
    /// candidate, because a key cannot wait for a frame. The answer says which line
    /// and caret it was computed for, and one for other words is dropped, never
    /// applied -- the keys typed while the question was out are the operator's, and
    /// the ranges of an older answer address text that is no longer there.
    pub fn set_completion(&mut self, completion: Completion) -> Option<UiIntent> {
        let (line, cursor) = self.input_line();
        let update = self
            .screen
            .completion
            .receive_pipe(completion, &line, cursor);
        self.apply_completion_update(update)
    }

    /// Writes an accepted edit before sending its follow-up query.
    fn apply_completion_update(&mut self, update: client::CompletionUpdate) -> Option<UiIntent> {
        if let Some((text, caret)) = update.edit {
            self.screen.input.clear();
            self.screen.input.insert_str(&text);
            self.screen.input.set_cursor(caret);
            self.dirty = true;
        }
        if update.changed {
            self.dirty = true;
        }
        update
            .request
            .map(|(line, cursor)| UiIntent::Complete { line, cursor })
    }

    /// The line the operator is on, for a `Complete` intent.
    pub fn input_line(&self) -> (String, usize) {
        (
            self.screen.input.text().to_string(),
            self.screen.input.cursor(),
        )
    }

    /// Whether the startup cover is still visible.
    ///
    /// # Invariant
    ///
    /// A UI successor inherits this state: a cover the operator dismissed must not
    /// return after evolution. See `docs/notes/client-ui-evolve.md`.
    pub(crate) fn cover_visible(&self) -> bool {
        self.screen.cover.is_some()
    }

    /// Releases this window's console reader before its successor starts.
    ///
    /// # Invariant
    ///
    /// The predecessor stays alive only as a supervisor; it must not keep a
    /// blocking stdin read that can steal the successor's events.
    pub(crate) fn stop_input(&mut self) {
        self.input.close();
    }

    /// The terminal measurement a cover successor inherits.
    pub(crate) fn handoff_picker(&self) -> Option<String> {
        self.cover_picker.as_ref().map(|picker| {
            let protocol = match picker.protocol_type() {
                ProtocolType::Halfblocks => "halfblocks",
                ProtocolType::Sixel => "sixel",
                ProtocolType::Kitty => "kitty",
                ProtocolType::Iterm2 => "iterm2",
            };
            let size = picker.font_size();
            format!("{protocol}:{}:{}", size.width, size.height)
        })
    }

    /// Drops the rows on screen when the client moved to another endpoint.
    ///
    /// # Invariant
    ///
    /// The geometry this window reported belonged to the client that asked for those
    /// windows: the new one starts with none, so the dedupe caches must go with them.
    /// A report held back as "unchanged" would leave the new client with no viewport
    /// for a pane it never heard of, and a window no fill ever reaches.
    pub fn drop_windows(&mut self) {
        for name in self.screen.panes.windows() {
            self.screen.panes.forget(&name);
        }
        self.reset_client_geometry();
        self.dirty = true;
    }

    /// What kind of thing the status line says, for its colour.
    pub fn set_status_kind(&mut self, kind: LineKind) {
        if self.screen.status_kind != kind {
            self.screen.status_kind = kind;
            self.dirty = true;
        }
    }

    /// How the events area is divided, as the command layer last said.
    ///
    /// # Invariant
    ///
    /// The layout's `shown` is the whole of which panes exist: the client states the
    /// sessions it renders, and a pane this window invented would be one no frame is
    /// ever addressed to -- the client fills, watches and draws only what it shows.
    pub fn set_layout(&mut self, layout: &Layout) {
        if !layout.command.is_empty() {
            self.note_window = layout.command.clone();
        }
        // A sticky target the roster no longer lists is a session that is gone.
        if let Some(sticky) = &self.screen.sticky_session
            && !layout.listed.iter().any(|row| row.name == *sticky)
        {
            self.screen.sticky_session = None;
        }
        self.screen.panes.layout(layout);
        self.dirty = true;
    }

    /// The cap, margin and outline width the command layer last set.
    pub fn set_render(&mut self, block_size: usize, box_edge: usize, outline_width: usize) {
        self.screen.panes.set_block_size(block_size);
        self.screen.panes.set_box_edge(box_edge);
        self.screen.panes.set_outline_width(outline_width);
        self.dirty = true;
    }

    /// One window's history outline: the whole node list, key marks merged.
    pub fn set_outline(&mut self, window: &str, nodes: &[client::protocol::OutlineNode]) {
        self.screen.panes.set_outline(window, nodes);
        self.dirty = true;
    }

    /// Places one window's events at a transcript row the run holds.
    pub fn jump_to(&mut self, window: &str, index: i64) {
        if let Some(offset) = self.screen.panes.jump_offset(window, index)
            && let Some(pane) = self.screen.panes.get_mut(window)
        {
            pane.jump_to(offset);
            self.dirty = true;
        }
    }

    /// Keeps only the client's closed transcript interval.
    pub fn trim_rows(&mut self, window: &str, lo: i64, hi: i64) {
        if self.screen.panes.trim(window, lo, hi) > 0 {
            self.dirty = true;
        }
    }

    /// A session stopped: its turn ended, and the window marks it unseen.
    ///
    /// # Invariant
    ///
    /// The client raises the notice; the window marks a hidden session unseen.
    /// All of that session's clocks stop, even if a tool supplied no verdict.
    /// A cancelled turn never reaches here: the command layer does not announce
    /// an asked-for stop. See `docs/notes/tui-lib.md`.
    pub fn stopped(&mut self, session: &str, _failed: bool) {
        self.stop_window_clocks(session);
        if !self.screen.panes.is_shown(session) {
            self.screen.panes.mark_unseen(session);
        }
        self.dirty = true;
    }

    /// The session the sticky `session` argument names, as the command layer said.
    pub fn set_sticky_session(&mut self, name: Option<&str>) {
        let name = name.map(str::to_string);
        if self.screen.sticky_session == name {
            return;
        }
        self.screen.sticky_session = name;
        self.dirty = true;
    }

    /// Something this front-end says about itself: on the status line, where the
    /// harness's own state is read.
    ///
    /// # Invariant
    ///
    /// Never the command line. SPEC gives that row to `cmd` and `cmd_result`, and
    /// it keeps only the newest one, so a note about the window joins a ticker of
    /// commands the operator typed -- which is how "starting one" came to sit
    /// where an input line is expected. See `docs/notes/tui-lib.md`.
    pub fn say(&mut self, kind: LineKind, text: impl Into<String>) {
        let text = text.into();
        self.screen.note(kind, text);
        self.dirty = true;
    }

    /// Adds a finished line to the window `name` names, written as transcript row `index`.
    pub fn push(&mut self, name: &str, kind: LineKind, text: impl Into<String>, index: i64) {
        self.screen.panes.line(name, kind, text, index);
        self.dirty = true;
    }

    /// Inserts a client-ordered page at its canonical transcript anchor.
    ///
    /// # Invariant
    ///
    /// The client supplies `before`; the pane only places blocks around unchanged
    /// visible tops and never writes `offset`. See `docs/notes/tui-log.md`.
    pub fn insert_rows(&mut self, name: &str, rows: &[client::render_wire::PastRow], before: i64) {
        self.finish_page_clocks(rows);
        if self.screen.panes.insert(name, rows, before) > 0 {
            self.dirty = true;
        }
    }

    /// Replaces the window's whole run with finished objects, in order.
    pub fn replace_rows(&mut self, name: &str, rows: &[client::render_wire::PastRow]) {
        self.finish_page_clocks(rows);
        self.screen.panes.replace(name, rows);
        self.dirty = true;
    }

    /// A finished page result is also a verdict.
    fn finish_page_clocks(&mut self, rows: &[client::render_wire::PastRow]) {
        for row in rows {
            if let client::render_wire::PastRow::Block { key, .. } = row {
                self.stop_clock(key);
            }
        }
    }

    /// Empties the window a deleted session's lines were read in.
    ///
    /// # Invariant
    ///
    /// The name may come back, so nothing of the last session survives it: a
    /// session made again under the same name opens on its own first line. See
    /// `docs/notes/tui-lib.md`.
    pub fn forget(&mut self, name: &str) {
        // Its window is gone, so its clocks count for nothing: a block nobody holds
        // cannot be redrawn.
        self.running.retain(|_, clock| clock.window != name);
        self.screen.panes.forget(name);
        self.dirty = true;
    }

    /// Whether the operator has typed anything since the last send.
    pub fn input_is_empty(&self) -> bool {
        self.screen.input.is_empty()
    }

    /// Puts a line back into the prompt, cursor at the end. The counterpart of Enter.
    pub fn restore_input(&mut self, text: &str) {
        self.screen.completion.close();
        self.screen.input.clear();
        self.screen.input.insert_str(text);
        self.screen.input.to_document_end();
        self.dirty = true;
    }

    /// Restores a draft and its byte cursor after a window handoff.
    pub fn restore_input_at(&mut self, text: &str, cursor: usize) {
        self.screen.completion.close();
        self.screen.input.clear();
        self.screen.input.insert_str(text);
        self.screen.input.set_cursor(cursor);
        self.dirty = true;
    }

    /// Appends to the block `key` names, in the window `name` names.
    ///
    /// # Invariant
    ///
    /// SPEC's `output (colored markdown)` is the block's own document: a delta joins
    /// it, and the rows are what it says at the width the block has. No other kind
    /// keeps a document, and none of them re-lays-out on a delta.
    /// A body the client has already made rows of: SPEC's `output`, wrapped once.
    pub fn document(
        &mut self,
        name: &str,
        key: &str,
        kind: LineKind,
        tag: &str,
        rows: &[Vec<client::render_wire::DocumentSpan>],
        code_blocks: &[client::render_wire::CodeBlock],
        done: bool,
        index: i64,
    ) {
        self.screen
            .panes
            .document(name, key, kind, tag, rows, code_blocks, done, index);
        self.dirty = true;
    }

    pub fn stream(
        &mut self,
        name: &str,
        key: &str,
        kind: LineKind,
        prefix: &str,
        text: &str,
        done: bool,
        index: i64,
        links: &[client::protocol::PathMark],
    ) {
        // The verdict ends the call this output belongs to: its row stops counting.
        if done {
            self.stop_clock(key);
        }
        if kind != LineKind::Assistant {
            self.screen
                .panes
                .stream(name, key, kind, prefix, text, done, index, links);
            self.dirty = true;
        }
    }

    /// Drops what one window holds: SPEC's command area shows only the current pair.
    pub fn clear(&mut self, name: &str) {
        self.screen.panes.clear(name);
        self.dirty = true;
    }

    /// Replaces what one block holds: a call's structure, once it is known.
    pub fn rewrite(&mut self, name: &str, key: &str, text: &str) {
        self.screen.panes.rewrite(name, key, text);
        self.dirty = true;
    }

    /// Shows a call's name and fields as a structured section, and starts the clock
    /// on the result row created beside it.
    ///
    /// # Invariant
    ///
    /// `started_at` is the server's, so a window that opened mid-run counts from the
    /// beginning of the call; a start no row kept (`0`) is this window's arrival,
    /// which is the earliest instant it can honestly claim. See `docs/notes/tui-lib.md`.
    pub fn describe(
        &mut self,
        name: &str,
        key: &str,
        head: &client::protocol::Head,
        started_at: i64,
        index: i64,
    ) {
        self.screen.panes.describe(name, key, head, index);
        self.dirty = true;
        // Invariant: a stored command row opens no result clock or placeholder.
        if key
            .strip_prefix(client::CALL_KEY)
            .is_some_and(|row| row.starts_with(client::COMMAND_ROW_PREFIX))
        {
            return;
        }
        let started_ms = match started_at > 0 {
            true => started_at,
            false => wall_millis(),
        };
        let Some(call_id) = key.strip_prefix(client::CALL_KEY) else {
            return;
        };
        let result_key = format!("{}{call_id}", client::RESULT_KEY);
        self.running.insert(
            result_key,
            RunClock {
                window: name.to_string(),
                started_ms,
                drawn: String::new(),
            },
        );
    }

    /// Whether a tool is running here: the one reason this window draws a frame no
    /// event caused.
    pub fn is_running(&self) -> bool {
        !self.running.is_empty()
    }

    /// Redraws the spinner and clock of every running result, and answers whether one moved.
    ///
    /// # Invariant
    ///
    /// Only running results are visited -- there are as many as a turn runs at once --
    /// and a row is written only when the label it spells changed, so the frame this
    /// asks for is one the operator can see is different.
    pub fn tick(&mut self) -> bool {
        let now = wall_millis();
        let phase = ((now / 100).rem_euclid(SPINNER.len() as i64)) as usize;
        let mut moved = false;
        for (key, clock) in &mut self.running {
            let elapsed = client::protocol::spent((now - clock.started_ms).max(0) as u64);
            let label = format!("{} {elapsed} ", SPINNER[phase]);
            if label == clock.drawn {
                continue;
            }
            clock.drawn = label;
            self.screen.panes.progress(&clock.window, key, &clock.drawn);
            moved = true;
        }
        self.dirty |= moved;
        moved
    }

    /// Stops the clock of the result block `key` names, if one runs.
    ///
    /// # Invariant
    ///
    /// Keyed by the result because that is where the verdict arrives. A block a
    /// window no longer holds is nothing to stop, so a key nobody opened is not an error.
    fn stop_clock(&mut self, result_key: &str) {
        if let Some(clock) = self.running.remove(result_key) {
            self.screen.panes.progress(&clock.window, result_key, "");
        }
    }

    /// Stops every clock belonging to a session whose turn has ended.
    fn stop_window_clocks(&mut self, window: &str) {
        let keys: Vec<String> = self
            .running
            .iter()
            .filter_map(|(key, clock)| (clock.window == window).then(|| key.clone()))
            .collect();
        for key in keys {
            self.stop_clock(&key);
        }
    }

    /// The label of a block that learned its outcome after it opened.
    pub fn relabel(&mut self, name: &str, key: &str, tag: &str, kind: LineKind) {
        // A verdict ends the call, however it arrived; stopping twice is idempotent.
        self.stop_clock(key);
        self.screen.panes.relabel(name, key, tag, kind);
        self.dirty = true;
    }

    pub fn draw(&mut self) -> anyhow::Result<()> {
        // Nothing changed: nothing is written. The cover is the one exception.
        // See `docs/notes/tui-cover.md`.
        if !self.dirty && !self.cover_awaiting_size() {
            return Ok(());
        }
        let seen = (self.screen.input.text().len(), self.screen.input.cursor());
        let typed = self.input_seen != Some(seen);
        self.input_seen = Some(seen);
        let frame = guarded(|| {
            present(
                &mut self.terminal,
                &mut self.screen,
                &mut self.cursor_hidden,
                typed,
            )
        });
        match frame {
            Ok(Ok(area)) => self.input_area = area,
            Ok(Err(error)) => return Err(error),
            // Abandoned, not fatal: the screen is cleared, and the row says why.
            Err(payload) => {
                let _ = self.terminal.clear();
                self.say(LineKind::Error, frame_failed(&payload));
            }
        }
        // Cleared only after the frame landed, so a failed paint is retried.
        self.dirty = false;
        Ok(())
    }

    /// Whether the cover is up and has not been drawn for this terminal size.
    ///
    /// # Invariant
    ///
    /// The first frame is drawn before any event, when the terminal may still be
    /// reporting the size it had a moment ago: a cover painted into an empty area
    /// draws nothing, and nothing else asks for a second one. See
    /// `docs/notes/tui-cover.md`.
    fn cover_awaiting_size(&self) -> bool {
        let Some(cover) = &self.screen.cover else {
            return false;
        };
        let Ok(size) = self.terminal.size() else {
            return false;
        };
        cover.painted() != Some((size.width, size.height))
    }

    /// Waits for the operator, painting a frame before every wait.
    pub async fn next_event(&mut self) -> Option<UiEvent> {
        loop {
            if let Some(intent) = self.queued_intents.pop_front() {
                return Some(UiEvent::Intent(intent));
            }
            // A click is a command, and commands go through the loop that already
            // knows how to send one.
            if let Some(operation) = self.clicked.take() {
                return Some(UiEvent::Intent(UiIntent::Operate { operation }));
            }
            // Painted before anything is asked: a changed line is on the screen before
            // the loop leaves. See `docs/notes/tui-lib.md`.
            if self.draw().is_err() {
                return None;
            }
            // The line, and each pane's height: asked here, where every key and
            // every frame comes back through.
            if self.asks_client {
                let (line, cursor) = self.input_line();
                if self.screen.completion.line_changed(&line, cursor) {
                    self.dirty = true;
                    return Some(UiEvent::Intent(UiIntent::Complete { line, cursor }));
                }
                let rooms = self.screen.panes.rooms();
                if rooms != self.rooms {
                    self.rooms = rooms.clone();
                    return Some(UiEvent::Intent(UiIntent::Room { windows: rooms }));
                }
                // A pane that reports no width is wrapped at the client's default and
                // wraps the row again.
                let columns = self.screen.panes.columns();
                if columns != self.columns {
                    self.columns = columns.clone();
                    return Some(UiEvent::Intent(UiIntent::Columns { windows: columns }));
                }
                // The client owns the interval and maps this geometry onto it. A report is a change, never a frame.
                let viewed = self.screen.panes.views();
                if !same_view(&self.viewed, &viewed, &self.rooms) {
                    self.viewed = viewed.clone();
                    return Some(UiEvent::Intent(UiIntent::Viewport { windows: viewed }));
                }
            }
            let next = self.next_term().await?;
            if let (Some(log), Ok(event)) = (self.key_log.as_mut(), &next) {
                use std::io::Write as _;
                let _ = writeln!(log, "{:?}", event);
                let _ = log.flush();
            }
            // Every event kind is handled; a resize only needs the redraw it asks for.
            match next {
                Ok(TermEvent::Key(key)) => {
                    // Windows reports Release too; without the filter one key acts twice.
                    if !Self::actionable(&key) {
                        continue;
                    }
                    // The cover consumes one gesture, except the window's quit shortcut.
                    if self.screen.dismiss_cover() {
                        self.dirty = true;
                        if let Some(action) = Self::shortcut(&key) {
                            return Some(action);
                        }
                        continue;
                    }
                    // Every key marks a frame: `draw` skips one nothing changed for.
                    // See `docs/notes/tui-paste.md`.
                    self.dirty = true;
                    let action = self
                        .handle_key(key)
                        .or_else(|| self.completer.wants().then_some(UiEvent::Recomplete));
                    if let Some(action) = action {
                        return Some(action);
                    }
                }
                Ok(TermEvent::Mouse(mouse)) => {
                    // A click must not operate the window hidden under the cover.
                    if self.screen.dismiss_cover() {
                        self.dirty = true;
                        continue;
                    }
                    self.handle_mouse(mouse);
                }
                // One string, so a pasted block stays a block: see `paste`.
                Ok(TermEvent::Paste(text)) => {
                    self.screen.dismiss_cover();
                    self.pasted_block(text);
                }
                Ok(TermEvent::Resize(..)) => self.dirty = true,
                _ => {}
            }
        }
    }

    /// The next terminal event, from the reader this window opened.
    async fn next_term(&mut self) -> Option<std::io::Result<TermEvent>> {
        self.input.next().await
    }

    /// Whether a key event drives the UI: presses and repeats, never releases.
    fn actionable(key: &KeyEvent) -> bool {
        !matches!(key.kind, KeyEventKind::Release)
    }

    /// The one key that is not editing: leaving, on Ctrl+Q. See `docs/notes/tui-lib.md`.
    ///
    /// # Invariant
    ///
    /// Ctrl, not Alt: the console's own gestures are off ([`QuickEdit`]), so the
    /// plain key reaches this window, and Alt is left for the terminal's own menu on
    /// the platforms that have one.
    fn shortcut(key: &KeyEvent) -> Option<UiEvent> {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            // Case-insensitive: Shift+Ctrl+Q arrives as 'Q'.
            KeyCode::Char('q' | 'Q') if control => Some(UiEvent::Intent(UiIntent::Quit)),
            // SPEC's outline fold: the width is the client's setting, so the
            // gesture asks the client to toggle it.
            KeyCode::Char('o' | 'O') if control => Some(UiEvent::Intent(UiIntent::Operate {
                operation: client::protocol::Operation::ToggleOutline,
            })),
            _ => None,
        }
    }

    /// The keys that act on the terminal, not on the conversation.
    fn console_key(key: &KeyEvent) -> Option<ConsoleAction> {
        if !key.modifiers.contains(KeyModifiers::CONTROL) {
            return None;
        }
        match key.code {
            KeyCode::Char('c' | 'C') => Some(ConsoleAction::CopySelection),
            _ => None,
        }
    }

    /// Whether this key asks for the clipboard: `Ctrl+V`.
    ///
    /// # Invariant
    ///
    /// The console's own paste was turned off ([`QuickEdit`]), so the key this window
    /// reads is the key the operator pressed rather than a replay the terminal made.
    /// A terminal that still keeps Ctrl+V for itself pastes instead, which reaches
    /// this window as a whole `Paste`: with its text, and empty when it has none.
    /// Either way the clipboard is read once -- an empty one by `pasted_block`.
    fn clipboard_paste(key: &KeyEvent) -> bool {
        key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('v' | 'V'))
    }

    /// Whether this key is SPEC's delete: Shift+Delete, never a bare Delete.
    fn delete_key(key: &KeyEvent) -> bool {
        key.code == KeyCode::Delete && key.modifiers.contains(KeyModifiers::SHIFT)
    }

    /// Whether Enter breaks instead of sending: Shift or Alt (ESC CR), not plain Enter.
    fn line_break(key: &KeyEvent) -> bool {
        matches!(key.code, KeyCode::Enter)
            && key
                .modifiers
                .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
    }

    /// What a vertical arrow means, before any state is consulted.
    ///
    /// # Invariant
    ///
    /// Shift is the recall's, a bare arrow is the prompt's, and Ctrl+↓ is the
    /// sticky session's, so no two of them are the same keystroke. Whatever else
    /// the terminal sent with an arrow reaches nothing: the arrow means what it
    /// means. See `docs/notes/tui-lib.md`.
    fn arrow_key(key: &KeyEvent) -> Option<Arrow> {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Up if shift => Some(Arrow::LastCmd),
            KeyCode::Up => Some(Arrow::Line(true)),
            KeyCode::Down if shift => Some(Arrow::NextCmd),
            KeyCode::Down if control => Some(Arrow::Bottom),
            KeyCode::Down => Some(Arrow::Line(false)),
            _ => None,
        }
    }

    /// Performs one vertical arrow on the window.
    ///
    /// # Invariant
    ///
    /// The popup answers before the text does: it is what the operator is
    /// looking at, and moving the line behind it moves the text they are
    /// choosing for. See `docs/notes/tui-lib.md`.
    fn arrow(&mut self, action: Arrow) {
        match action {
            Arrow::LastCmd => self.history_prev(),
            Arrow::NextCmd => self.history_next(),
            Arrow::Bottom => self.screen.scroll_to_bottom(),
            Arrow::Line(up) => {
                if !self
                    .screen
                    .completion
                    .move_selection(if up { -1 } else { 1 })
                {
                    self.move_caret_row(up);
                }
            }
        }
    }

    /// Moves the caret one row of the prompt as the frame draws it.
    ///
    /// # Invariant
    ///
    /// The prompt is drawn in the rows `render::layout_input` cuts, and the
    /// caret moves through those rows: a long line wrapped over three of them is
    /// three rows to the arrows, not one. At the top or the bottom row there is
    /// nowhere to go, and the arrow does nothing.
    fn move_caret_row(&mut self, up: bool) {
        if let Some(at) = render::caret_row(&self.screen, self.input_area, up) {
            self.screen.input.set_cursor(at);
        }
    }

    /// One arrow key: the caret's, whatever else the terminal attached to it.
    ///
    /// # Invariant
    ///
    /// Only Shift changes what an arrow does, and only where SPEC says so. A
    /// terminal that sends Alt or Ctrl along with the arrows must not take the
    /// caret away from the operator. See `docs/notes/tui-lib.md`.
    fn handle_arrow(&mut self, key: KeyEvent) -> Option<UiEvent> {
        let word = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Up | KeyCode::Down => {
                if let Some(action) = Self::arrow_key(&key) {
                    self.arrow(action);
                }
            }
            KeyCode::Left => {
                // The caret moves, so the popup's token is stale: it goes.
                self.close_completion();
                if word {
                    self.screen.input.word_left();
                } else {
                    self.screen.input.left();
                }
            }
            KeyCode::Right => {
                self.close_completion();
                if word {
                    self.screen.input.word_right();
                } else {
                    self.screen.input.right();
                }
            }
            _ => {}
        }
        None
    }

    fn handle_key(&mut self, key: KeyEvent) -> Option<UiEvent> {
        if let Some(action) = Self::shortcut(&key) {
            return Some(action);
        }
        if let Some(action) = Self::console_key(&key) {
            self.console(action);
            return None;
        }

        if Self::line_break(&key) {
            self.newline();
            return None;
        }

        // Above the Alt branch and the Ctrl swallow: a forwarded ^V carries
        // CONTROL, and both branches below would drop it.
        if Self::clipboard_paste(&key) {
            self.paste_from_clipboard();
            return None;
        }

        // An arrow is the caret's: a modifier the terminal sends must not take it away.
        if matches!(
            key.code,
            KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
        ) {
            return self.handle_arrow(key);
        }

        // Alt is the terminal's: no menu of this window's is on it, so its keys are
        // swallowed here.
        if key.modifiers.contains(KeyModifiers::ALT) {
            return None;
        }

        // Ctrl+<letter> must not insert its letter where a terminal delivers it.
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return None;
        }

        // With nothing typed to edit, Shift+Delete acts on the sticky session.
        if self.screen.input.is_empty()
            && Self::delete_key(&key)
            && let Some(target) = self.screen.sticky_session.clone()
        {
            self.close_completion();
            return Some(UiEvent::Intent(UiIntent::Operate {
                operation: client::protocol::Operation::DeleteSession { session: target },
            }));
        }

        if edit_input(
            &mut self.screen.input,
            &mut self.screen.completion,
            key.code,
        ) {
            self.dirty = true;
            return None;
        }

        match key.code {
            KeyCode::Esc => self.close_completion(),
            KeyCode::Tab => {
                let (line, cursor) = self.input_line();
                let update = if self.asks_client {
                    self.screen.completion.tab_pipe(&line, cursor)
                } else {
                    self.screen
                        .completion
                        .tab_local(&self.completer, &line, cursor)
                };
                if let Some(intent) = self.apply_completion_update(update) {
                    return Some(UiEvent::Intent(intent));
                }
            }
            KeyCode::Enter => {
                let raw = self.screen.input.text().trim().to_string();
                if raw.is_empty() {
                    return None;
                }
                self.screen.input.clear();
                self.close_completion();
                if self.history.last().map(String::as_str) != Some(raw.as_str()) {
                    self.history.push(raw.clone());
                }
                self.history_pos = None;
                return Some(UiEvent::Intent(UiIntent::Submit { line: raw }));
            }
            KeyCode::Char(c) => {
                self.screen.input.insert(c);
                // Typing is a frame of its own, always, even while an answer streams.
                // See `docs/notes/tui-lib.md`.
                self.dirty = true;
                self.refresh_completion();
            }
            KeyCode::Backspace => {
                self.screen.input.backspace();
                self.dirty = true;
                self.refresh_completion();
            }
            // A page is the log window, not a fixed ten rows, so short terminals work too.
            KeyCode::PageUp => {
                let page = self.page_height() as i64;
                self.screen.scroll_by(page);
                // On a screen that does not move, the key looked dead while the offset had already changed.
                self.dirty = true;
            }
            KeyCode::PageDown => {
                let page = self.page_height() as i64;
                self.screen.scroll_by(-page);
                self.dirty = true;
            }
            _ => {}
        }
        None
    }

    /// The mouse points at a pane: a notch scrolls it three rows, a held modifier
    /// one. See `docs/notes/tui-lib.md`.
    fn handle_mouse(&mut self, mouse: MouseEvent) {
        // The input box has a mouse of its own: the caret, and what a drag selects.
        if self.input_mouse(&mouse) {
            return;
        }
        let rows = Self::wheel_rows(&mouse);
        let pressed = matches!(mouse.kind, MouseEventKind::Down(_));
        if rows.is_none() && !pressed {
            return;
        }
        let Ok(size) = self.terminal.size() else {
            return;
        };
        let Some(hit) =
            self.screen
                .session_at_row(size.width, size.height, mouse.column, mouse.row)
        else {
            return;
        };
        if let Some(rows) = rows {
            // The wheel moves what it is over -- a window, the list, an opened
            // item's box -- and writes no state any key reads.
            self.screen
                .scroll_at(size.width, size.height, mouse.column, mouse.row, rows);
            self.dirty = true;
            return;
        }
        self.dirty = true;
        // Not a click on the row under it: over the list it pins the list itself.
        if hit.part == Part::Bottom {
            self.screen.panes.pin(&hit.name);
            return;
        }
        if hit.part == Part::StreamBottom {
            self.screen.panes.pin_streaming(&hit.name);
            return;
        }
        if hit.part == Part::OutlineBottom {
            self.screen.panes.outline_to_bottom(&hit.name);
            return;
        }
        // SPEC's clicks: a name selects a window, the top bar of one folds it and
        // points the reading at it.
        match hit.part {
            Part::Header => {
                self.screen.panes.toggle_header(&hit.name);
                self.clicked = Some(client::protocol::Operation::StickySession {
                    session: hit.name.clone(),
                })
            }
            // A row that names no session is only a group, and the only thing that
            // can happen to it is folding.
            Part::Fold => self.screen.panes.toggle_row(&hit.name),
            // The pin column toggles the row's path mark: every session under it and
            // the archive sweep answer to that one mark.
            Part::Pin => {
                let marked = self
                    .screen
                    .panes
                    .row_of(&hit.name)
                    .is_some_and(|row| row.marked);
                self.clicked = Some(client::protocol::Operation::MarkPath {
                    path: hit.name.clone(),
                    marked: !marked,
                });
            }
            // The outline's own clicks: the mark column toggles the key mark, the
            // label beside it jumps the events to the answer.
            Part::Outline => {
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                    && let Some((window, index, marked, mark_column)) =
                        self.screen
                            .outline_click(size.width, size.height, mouse.column, mouse.row)
                {
                    self.clicked = Some(match mark_column {
                        true => client::protocol::Operation::MarkNode {
                            session: window,
                            index,
                            marked: !marked,
                        },
                        false => client::protocol::Operation::JumpToNode {
                            session: window,
                            index,
                        },
                    });
                }
            }
            Part::List => {
                if !self.is_session_row(&hit.name) {
                    self.screen.panes.toggle_row(&hit.name);
                    return;
                }
                // Alt carries range where Shift is kept for text selection;
                // Ctrl toggles one, a bare click selects alone.
                let gesture = if mouse.modifiers.contains(KeyModifiers::SHIFT)
                    || mouse.modifiers.contains(KeyModifiers::ALT)
                {
                    client::protocol::SelectGesture::Range
                } else if mouse.modifiers.contains(KeyModifiers::CONTROL) {
                    client::protocol::SelectGesture::Toggle
                } else {
                    client::protocol::SelectGesture::Plain
                };
                // Session rows on screen at click time; group and folded rows
                // are out: the same rows the click could land on.
                let visible = self
                    .screen
                    .panes
                    .list_rows()
                    .iter()
                    .filter(|row| row.session)
                    .map(|row| row.name.clone())
                    .collect();
                self.clicked = Some(client::protocol::Operation::SelectSession {
                    session: hit.name.clone(),
                    gesture,
                    visible,
                });
            }
            // A code block's button copies before the press can toggle its item.
            Part::Pane => {
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                    && let Some(code) =
                        self.screen
                            .code_block_at(size.width, size.height, mouse.column, mouse.row)
                {
                    self.copy_code_block(&code);
                    return;
                }
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                    && let Some((window, target)) =
                        self.screen
                            .link_at(size.width, size.height, mouse.column, mouse.row)
                {
                    self.open_link(window, target);
                    return;
                }
                if let Some(name) =
                    self.screen
                        .streaming_at(size.width, size.height, mouse.column, mouse.row)
                {
                    self.screen.panes.toggle_streaming(&name);
                    return;
                }
                if let Some(at) =
                    self.screen
                        .item_at(size.width, size.height, mouse.column, mouse.row)
                {
                    self.screen.panes.toggle_at(at);
                }
            }
            _ => {}
        }
    }

    /// What the pointer did to the input box, if that is where it was.
    ///
    /// # Invariant
    ///
    /// The box answers for its own rows only: a click that misses it belongs to
    /// the window, and the session under the pointer keeps it.
    fn input_mouse(&mut self, mouse: &MouseEvent) -> bool {
        let area = self.input_area;
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                // A press ends the drag that was before it, wherever that was.
                self.dragging = None;
                let Some(offset) =
                    render::input_offset(&self.screen, area, mouse.column, mouse.row)
                else {
                    return false;
                };
                // A click puts the caret where it landed, and ends the selection.
                self.screen.input.set_cursor(offset);
                self.close_completion();
                self.dragging = Some(offset);
                self.dirty = true;
                true
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let Some(anchor) = self.dragging else {
                    return false;
                };
                let Some(offset) = self.clamped_offset(area, mouse.column, mouse.row) else {
                    return false;
                };
                self.screen.input.select(anchor, offset);
                self.dirty = true;
                true
            }
            MouseEventKind::Up(_) => self.dragging.take().is_some(),
            // Any other button ends the drag as well: the button that was down
            // is not the one that is.
            MouseEventKind::Down(_) => {
                self.dragging = None;
                false
            }
            _ => false,
        }
    }

    /// Where a drag lands, with the pointer pulled back into the box.
    fn clamped_offset(&self, area: Rect, column: u16, row: u16) -> Option<usize> {
        let row = row.clamp(area.y, area.bottom().saturating_sub(1));
        let column = column.clamp(area.x, area.right().saturating_sub(1));
        render::input_offset(&self.screen, area, column, row)
    }

    /// Whether this row of the list names a session, and not only the ones below it.
    fn is_session_row(&self, name: &str) -> bool {
        self.screen
            .panes
            .row_of(name)
            .is_some_and(|row| row.session)
    }

    /// The window a line of this front-end's own belongs to.
    pub fn command_window(&self) -> String {
        self.screen
            .panes
            .command()
            .map(|pane| pane.name.clone())
            .unwrap_or_default()
    }

    /// Rows a wheel event scrolls, positive into the past; `None` for anything else.
    fn wheel_rows(mouse: &MouseEvent) -> Option<i64> {
        let rows: i64 = if mouse.modifiers.intersects(gesture_modifiers()) {
            1
        } else {
            3
        };
        match mouse.kind {
            MouseEventKind::ScrollUp => Some(rows),
            MouseEventKind::ScrollDown => Some(-rows),
            _ => None,
        }
    }

    /// What one page-up should move: the rows of the pane being scrolled.
    fn page_height(&mut self) -> usize {
        let Ok(size) = self.terminal.size() else {
            return 1;
        };
        self.screen.page_height(size.width, size.height)
    }

    /// A paste is text, never a keystroke replay: a newline inside it must not
    /// press Enter.
    fn paste(&mut self, raw: &str) {
        let text = clipboard::paste_text(raw);
        if text.is_empty() {
            return;
        }
        self.screen.insert_paste(&text);
        self.dirty = true;
    }

    /// What the terminal delivered as a paste, and what an empty one means.
    ///
    /// # Invariant
    ///
    /// An empty block is the terminal saying it had no text to hand over, never
    /// the operator pasting nothing: a terminal that keeps Ctrl+V for itself
    /// pastes the clipboard's text, and a clipboard holding only a picture gives
    /// it none. So it is answered by reading the clipboard here, the only place a
    /// picture can be read. See `docs/notes/tui-paste.md`.
    fn pasted_block(&mut self, text: String) {
        if text.is_empty() {
            self.paste_from_clipboard();
        } else {
            self.paste(&text);
        }
    }

    /// Ctrl+V: the clipboard, when the terminal did not paste it for us.
    ///
    /// # Invariant
    ///
    /// The image is tried first and the text second: a screenshot copied from an
    /// image tool can carry both formats, and the picture is what the operator
    /// meant. A clipboard that holds only text reaches the text branch untouched,
    /// and a clipboard this machine cannot read says so on the status line --
    /// nothing else about the window moves.
    fn paste_from_clipboard(&mut self) {
        let image = clipboard::paste_image();
        // Only a saved picture is a reference; the rest falls through to text.
        if let Some(reference) = image_reference_of(&image) {
            self.screen.insert_paste(&reference);
            self.dirty = true;
            return;
        }
        // The image tool's own words, kept in case the text read has none.
        let image_failure = image_failure_of(&image);
        match clipboard::paste() {
            clipboard::FromClipboard::Ok(text) => self.paste(&text),
            clipboard::FromClipboard::Empty => {
                // An empty clipboard is silence, unless the image read refused:
                // then the refusal is the only thing there is to say.
                if let Some(why) = image_failure {
                    self.say(LineKind::Error, format!("paste: {why}"));
                }
            }
            clipboard::FromClipboard::NoTool => self.say(
                LineKind::Error,
                "paste: no clipboard tool here; the terminal's own paste still works",
            ),
            clipboard::FromClipboard::Failed(why) => {
                self.say(LineKind::Error, format!("paste: {why}"))
            }
        }
        self.dirty = true;
    }

    /// Ctrl+C copies the selection: the one clipboard write a console without
    /// QuickEdit no longer does by itself.
    fn console(&mut self, action: ConsoleAction) {
        match action {
            ConsoleAction::CopySelection => self.copy_selection(),
        }
        self.dirty = true;
    }

    /// Copies one fenced code block whole and reports the clipboard tool's outcome.
    fn copy_code_block(&mut self, text: &str) {
        match clipboard::copy(text) {
            clipboard::Copied::Ok { chars, tool } => self.say(
                LineKind::System,
                format!("copied code block: {chars} characters ({tool})"),
            ),
            clipboard::Copied::Empty => self.say(LineKind::System, "copy: the code block is empty"),
            clipboard::Copied::NoTool => self.say(
                LineKind::Error,
                "copy: no clipboard tool here; Alt+M frees the mouse so the terminal can select",
            ),
            clipboard::Copied::Failed(why) => {
                self.say(LineKind::Error, format!("copy failed: {why}"))
            }
        }
    }

    /// Copies the text the operator selected in the input box.
    fn copy_selection(&mut self) {
        let Some(chosen) = self.screen.input.selected_text().map(str::to_string) else {
            self.say(LineKind::System, "copy: nothing is selected");
            return;
        };
        match clipboard::copy(&chosen) {
            clipboard::Copied::Ok { chars, tool } => self.say(
                LineKind::System,
                format!("copied {chars} characters ({tool})"),
            ),
            clipboard::Copied::Empty => self.say(LineKind::System, "copy: the selection is empty"),
            clipboard::Copied::NoTool => self.say(
                LineKind::Error,
                "copy: no clipboard tool here; Alt+M frees the mouse so the terminal can select",
            ),
            clipboard::Copied::Failed(why) => {
                self.say(LineKind::Error, format!("copy failed: {why}"))
            }
        }
    }

    fn newline(&mut self) {
        self.screen.input.insert('\n');
        // The popup was about the token before the break, not the one after it.
        self.screen.completion.close();
    }

    /// Re-asks what the line wants, after something the answer depends on changed.
    ///
    /// # Invariant
    ///
    /// Marks the window dirty: an answer arriving while nothing is being typed is
    /// the only thing that changes the popup then, and nothing else would ask for
    /// the frame that shows it.
    pub fn refresh_completion(&mut self) {
        if self.asks_client {
            // Keep the drawn popup until the answer replaces it; `is_open` blocks stale applies.
            self.dirty = true;
        } else {
            let (line, cursor) = self.input_line();
            self.screen
                .completion
                .refresh_local(&self.completer, &line, cursor);
            self.dirty = true;
        }
    }

    fn close_completion(&mut self) {
        self.screen.completion.close();
    }

    /// Shift+↑: the last command line back into the prompt, and the one before
    /// it on the next press.
    ///
    /// # Invariant
    ///
    /// Never a bare ↑: the arrow belongs to the prompt's own lines, and a
    /// one-line prompt has no line above, so that key does nothing there. The
    /// walk stops at the oldest line, and [`Self::history_next`] is the way
    /// back. See `docs/notes/tui-lib.md`.
    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let pos = match self.history_pos {
            None => self.history.len() - 1,
            Some(0) => 0,
            Some(p) => p - 1,
        };
        let Some(line) = self.history.get(pos) else {
            return;
        };
        self.history_pos = Some(pos);
        self.screen.input.clear();
        self.screen.input.insert_str(line);
    }

    /// Shift+↓: the next command line, and past the newest one the prompt is
    /// empty again.
    ///
    /// # Invariant
    ///
    /// The other half of [`Self::history_prev`]'s walk, over the same list: one
    /// direction per arrow direction, so a line recalled by mistake is undone by
    /// the arrow opposite the one that recalled it. Past the newest line there is
    /// nothing to recall, and the prompt is cleared rather than left holding the
    /// line before it. See `docs/notes/tui-lib.md`.
    fn history_next(&mut self) {
        let Some(pos) = self.history_pos else {
            return;
        };
        let Some(line) = self.history.get(pos + 1) else {
            self.history_pos = None;
            self.screen.input.clear();
            return;
        };
        self.history_pos = Some(pos + 1);
        self.screen.input.clear();
        self.screen.input.insert_str(line);
    }

    /// Enables real OS opening and the project-local R3 cache for the pipe loop.
    pub(crate) fn configure_links(
        &mut self,
        open_sender: tokio::sync::mpsc::UnboundedSender<OpenFinished>,
        server_local: bool,
    ) {
        self.open_sender = Some(open_sender);
        self.server_local = server_local;
        self.links_live = true;
    }

    /// The last raw link this window accepted, for front-end observation.
    pub fn last_link(&self) -> Option<&client::render_wire::LinkTarget> {
        self.last_link.as_ref().map(|(_, target)| target)
    }

    pub(crate) fn open_finished(&mut self, done: OpenFinished) {
        match done.result {
            Ok(()) => {
                self.set_status_kind(LineKind::System);
                self.set_status(format!("opened {}", done.label));
            }
            Err(error) => {
                self.set_status_kind(LineKind::Error);
                self.set_status(format!("open {}: {error}", done.label));
            }
        }
        self.dirty = true;
    }

    /// Accepts one chunk answer and, while the file continues, asks for the next.
    pub(crate) fn receive_path_chunk(
        &mut self,
        request: u64,
        data: &str,
        next_offset: u64,
        eof: bool,
        error: Option<&str>,
    ) -> Option<UiIntent> {
        let progress = self
            .link_fetcher
            .receive(request, data, next_offset, eof, error)?;
        self.dirty = true;
        match progress {
            client::link::FetchProgress::Next(intent) => Some(intent),
            client::link::FetchProgress::Open { path, label } => {
                self.spawn_open(path.into_os_string(), label);
                None
            }
            client::link::FetchProgress::Failed(reason) => {
                self.set_status_kind(LineKind::Error);
                self.set_status(reason);
                None
            }
        }
    }

    fn open_link(&mut self, window: String, target: link::LinkTarget) {
        self.last_link = Some((window.clone(), target.clone()));
        if !self.links_live {
            self.set_status_kind(LineKind::System);
            self.set_status("link clicked".to_string());
            self.dirty = true;
            return;
        }
        match link::resolve(
            &target,
            self.screen.panes.link_place(&window),
            self.server_local,
            &self.local_cwd,
        ) {
            Ok(link::ResolvedLink::OpenUrl { url, label }) => {
                self.spawn_open(url.into(), label);
            }
            Ok(link::ResolvedLink::OpenPath { path, label }) => {
                self.spawn_open(path.into_os_string(), label);
            }
            Ok(link::ResolvedLink::FetchPath {
                canonical,
                file_name,
                label,
            }) => self.start_fetch(canonical, file_name, label),
            Err(reason) => {
                self.set_status_kind(LineKind::Error);
                self.set_status(format!("open link: {reason}"));
            }
        }
        self.dirty = true;
    }

    fn spawn_open(&mut self, target: std::ffi::OsString, label: String) {
        self.set_status_kind(LineKind::System);
        self.set_status(format!("opening {label}"));
        self.dirty = true;
        let sender = self.open_sender.clone();
        drop(tokio::task::spawn_blocking(move || {
            let result = open::that_detached(target);
            if let Some(sender) = sender {
                let _ = sender.send(OpenFinished { label, result });
            }
        }));
    }

    fn start_fetch(&mut self, canonical: String, file_name: String, label: String) {
        match self
            .link_fetcher
            .start(canonical.clone(), file_name, &label)
        {
            Ok(intent) => {
                self.set_status_kind(LineKind::System);
                self.set_status(format!("fetching {label} from {canonical}…"));
                self.queued_intents.push_back(intent);
            }
            Err(reason) => {
                self.set_status_kind(LineKind::Error);
                self.set_status(reason);
            }
        }
        self.dirty = true;
    }

    fn clean_link_cache(&mut self) {
        self.link_fetcher.cleanup();
    }

    /// Puts the terminal back. Idempotent, and also run on drop.
    pub fn restore(&mut self) -> anyhow::Result<()> {
        if self.restored {
            return Ok(());
        }
        let restored = &mut self.restored;
        let terminal = &mut self.terminal;
        Ok(restore_once(restored, || {
            restore_terminal(terminal.backend_mut())
        })?)
    }
}

impl Drop for Tui {
    fn drop(&mut self) {
        self.clean_link_cache();
        // A panicking caller must not leave the terminal in raw mode.
        let _ = self.restore();
    }
}

/// Paints `screen` and leaves the console caret on the prompt.
///
/// # Invariant
///
/// Every painted frame ends with the caret anchored and nothing is hidden: a
/// frame that writes the events area must not leave the console caret there, and
/// a caret that blinks on every repaint is what an IME follows. See
/// `docs/notes/tui-lib.md`.
fn present<B: ratatui::backend::Backend>(
    terminal: &mut Terminal<B>,
    screen: &mut Screen,
    cursor_hidden: &mut bool,
    typed: bool,
) -> anyhow::Result<Rect>
where
    B::Error: std::error::Error + Send + Sync + 'static,
{
    terminal.autoresize()?;
    let showing_cover = screen.cover.is_some();
    let input = {
        // The renderer writes the scroll bound back, hence `&mut`.
        let mut frame = terminal.get_frame();
        if let Some(cover) = screen.cover.as_mut() {
            cover.draw(&mut frame);
            Rect::default()
        } else {
            render::draw(&mut frame, screen)
        }
    };
    terminal.flush()?;
    terminal.swap_buffers();
    if showing_cover {
        if !*cursor_hidden {
            terminal.hide_cursor()?;
            *cursor_hidden = true;
        }
    } else {
        // After typing, what the row drew blank is said again: an IME writes into
        // the console, which the diff cannot see.
        if typed {
            for (y, x) in render::input_ends(screen, input) {
                terminal.set_cursor_position((x, y))?;
                ratatui::backend::Backend::clear_region(
                    terminal.backend_mut(),
                    ClearType::UntilNewLine,
                )?;
            }
        }
        if *cursor_hidden {
            terminal.show_cursor()?;
            *cursor_hidden = false;
        }
        terminal.set_cursor_position(render::caret(screen, input))?;
    }
    terminal.backend_mut().flush()?;
    Ok(input)
}

/// Runs one frame, with a panic in it caught rather than thrown at the window.
///
/// # Invariant
///
/// Drawing happens on every event, so a bug in it may not end the session: the frame
/// is abandoned, the status row says what broke, and the next event paints again. The
/// state a frame touches is owned by this window and rewritten whole next time, which
/// is what makes it sound to carry on. See `docs/notes/tui-lib.md`.
fn guarded<T>(frame: impl FnOnce() -> T) -> std::thread::Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(frame))
}

/// What a caught panic said, for a row an operator can read.
fn frame_failed(payload: &(dyn std::any::Any + Send)) -> String {
    let said = match payload.downcast_ref::<&str>() {
        Some(said) => said.to_string(),
        None => match payload.downcast_ref::<String>() {
            Some(said) => said.clone(),
            None => "the frame panicked".to_string(),
        },
    };
    format!("frame: {}", said.replace('\n', " "))
}

fn restore_terminal(out: &mut impl Write) -> io::Result<()> {
    // Evaluate every step even when an earlier one fails; each execute! flushes separately.
    restore_steps([
        // The shell this returns to reads its own keys, not this window's records.
        vt_input::release_win32_input(out),
        disable_raw_mode(),
        execute!(out, LeaveAlternateScreen),
        execute!(out, DisableBracketedPaste),
        // Leaving capture on would keep the wheel from the shell we return to.
        execute!(out, DisableMouseCapture),
        execute!(out, Show),
    ])
}

fn restore_steps(results: impl IntoIterator<Item = io::Result<()>>) -> io::Result<()> {
    let mut first_error = None;
    for result in results {
        if let Err(error) = result {
            if first_error.is_none() {
                first_error = Some(error);
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn restore_once(restored: &mut bool, restore: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    if *restored {
        return Ok(());
    }
    restore()?;
    *restored = true;
    Ok(())
}

/// Editing or moving invalidates the popup's token range, even if the key is a no-op.
///
/// # Invariant
///
/// The arrows are not here: they move the caret too, but they answer to
/// `handle_arrow`, which owns the modifiers a terminal may attach to them.
fn edit_input(input: &mut InputLine, completion: &mut CompletionSession, key: KeyCode) -> bool {
    if !matches!(key, KeyCode::Delete | KeyCode::Home | KeyCode::End) {
        return false;
    }
    completion.close();
    match key {
        KeyCode::Delete => input.delete(),
        KeyCode::Home => input.home(),
        KeyCode::End => input.end(),
        _ => return false,
    }
    true
}

/// Whether two reports of what the windows draw are the same band.
///
/// # Invariant
///
/// The rows a window holds are compared exactly; its scroll is compared in whole
/// pages, because half a page inside one band asks the copy for the same nothing --
/// and a message per wheel notch is a client write per wheel notch.
/// Whether two viewport reports are the same band.
///
/// # Invariant
///
/// Objects are compared a page at a time, while `follows` is exact: turning away
/// from the newest object is news at once, and half a page inside one band asks the
/// client for the same nothing. Window identity is exact: a different session at the
/// same ordinals is a different viewport and must be reported.
fn same_view(
    before: &[(String, usize, usize, bool)],
    now: &[(String, usize, usize, bool)],
    rooms: &[(String, usize)],
) -> bool {
    if before.len() != now.len() {
        return false;
    }
    before
        .iter()
        .zip(now)
        .all(|((name, first, last, follows), (now_name, f, l, s))| {
            let room = rooms
                .iter()
                .find(|(window, _)| window == name)
                .map(|(_, height)| (*height).max(1))
                .unwrap_or(1);
            name == now_name && follows == s && first / room == f / room && last / room == l / room
        })
}

/// A completer that always declines. Handy for tests and for headless modes.
pub struct NoCompleter;

impl Completer for NoCompleter {
    fn complete(&self, _line: &str, _cursor: usize) -> client::Offered {
        client::Offered::default()
    }
}

/// The reference the prompt shows for a pasted picture: `@multimodal(remote://local/<path>)`.
///
/// # Invariant
///
/// The machine is stated, because a bare value is read on the session's machine -- which
/// for a session working on a peer is the peer, where the clipboard's file is not. The
/// path itself is verbatim: a space needs no escaping, the `)` ends the value.
fn image_reference(path: &Path) -> String {
    format!(
        "@{}({}{}/{})",
        client::protocol::Reference::Multimodal.name(),
        client::protocol::meta_prefix(),
        client::protocol::local_machine(),
        path.display()
    )
}

/// The reference a clipboard's picture becomes, or `None` when the clipboard
/// holds no picture the prompt should show.
///
/// # Invariant
///
/// Only a saved picture is a reference. `NoImage` means the clipboard holds no
/// picture, `NoTool` means this machine has no way to read one, and `Failed`
/// means a tool refused -- all three leave the text branch to run, which is
/// where the reporting lives.
fn image_reference_of(image: &clipboard::ImageClipboard) -> Option<String> {
    match image {
        clipboard::ImageClipboard::Saved(path) => Some(image_reference(path)),
        clipboard::ImageClipboard::NoImage
        | clipboard::ImageClipboard::NoTool
        | clipboard::ImageClipboard::Failed(_) => None,
    }
}

/// What a refused image read said, or `None` when it had nothing to report.
///
/// # Invariant
///
/// Only a tool that ran and refused has words; the other three answers are not
/// failures and stay silent.
fn image_failure_of(image: &clipboard::ImageClipboard) -> Option<String> {
    match image {
        clipboard::ImageClipboard::Failed(why) => Some(why.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// One environment, as the table reads it.
    fn named(pairs: &[(&str, &str)]) -> Option<ProtocolType> {
        let environment: HashMap<&str, &str> = pairs.iter().copied().collect();
        named_protocol_where(|name| environment.get(name).map(|value| value.to_string()))
    }

    /// The terminals this window is actually opened in.
    #[test]
    fn what_the_environment_names() {
        let cells = Some(ProtocolType::Halfblocks);
        assert_eq!(named(&[("TERM_PROGRAM", "vscode")]), cells);
        assert_eq!(named(&[("TERM_PROGRAM", "Apple_Terminal")]), cells);
        assert_eq!(
            named(&[
                ("TERM_PROGRAM", "Windows_Terminal"),
                ("TERM_PROGRAM_VERSION", "1.24.12741.0"),
            ]),
            Some(ProtocolType::Sixel)
        );
        assert_eq!(
            named(&[
                ("TERM_PROGRAM", "Windows_Terminal"),
                ("TERM_PROGRAM_VERSION", "1.21.2911.0"),
            ]),
            cells
        );
        assert_eq!(
            named(&[("KONSOLE_VERSION", "220400")]),
            Some(ProtocolType::Sixel)
        );
        assert_eq!(
            named(&[("TERM_PROGRAM", "iTerm.app")]),
            Some(ProtocolType::Iterm2)
        );
        assert_eq!(named(&[("TERM", "xterm-256color")]), None);
    }

    /// The signals that still arrive through tmux and ssh, where no name is left.
    #[test]
    fn what_survives_a_wrapper() {
        let kitty = Some(ProtocolType::Kitty);
        assert_eq!(named(&[("WEZTERM_PANE", "3")]), kitty);
        assert_eq!(named(&[("KITTY_WINDOW_ID", "1")]), kitty);
        assert_eq!(named(&[("GHOSTTY_RESOURCES_DIR", "/opt/ghostty")]), kitty);
        assert_eq!(named(&[("TERM", "xterm-kitty")]), kitty);
        assert_eq!(
            named(&[("LC_TERMINAL", "iTerm2")]),
            Some(ProtocolType::Iterm2)
        );
        assert_eq!(
            named(&[("TERM", "mlterm-256color")]),
            Some(ProtocolType::Sixel)
        );
    }

    /// A version is compared by its numbers, not by its text.
    #[test]
    fn versions_are_numbers() {
        assert!(at_least("1.22.0.0", 1, 22));
        assert!(at_least("1.24.12741.0", 1, 22));
        assert!(at_least("2.0", 1, 22));
        assert!(!at_least("1.9.9999.0", 1, 22));
        assert!(!at_least("1.21", 1, 22));
        assert!(!at_least("", 1, 22));
    }
}
