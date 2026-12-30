//! Rendering: header, scrollable log, completion popup, input line.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::log::Shown;
use crate::panes::{Pane, Panes};
use crate::{LineKind, Screen};

/// SPEC's `hot-key` for the sticky session's newest row, written once.
///
/// # Invariant
///
/// The reminder row and the button drawn over a view scrolled off its bottom both
/// compose their words from this key, so neither can name a key the other does
/// not. See `docs/notes/tui-render.md`.
macro_rules! bottom_key {
    () => {
        "Ctrl+\u{2193}"
    };
    (entry) => {
        concat!(bottom_key!(), " to bottom")
    };
    (hint) => {
        concat!(" \u{2193} bottom \u{00b7} ", bottom_key!(), " ")
    };
}

/// SPEC's `hot-key` list, one binding per entry: the reminder row says these and
/// nothing else.
///
/// # Invariant
///
/// SPEC is the source of truth, so a binding SPEC does not name is not on the row
/// -- an operator reads a reminder as the whole keyboard. See
/// `docs/notes/tui-render.md`.
pub const HELP: &[&str] = &[
    "Shift+Enter newline",
    "PageUp/PageDown scroll",
    bottom_key!(entry),
    "Shift+\u{2191}/\u{2193} cmd line",
    "Shift+Delete delete session",
    "Ctrl+V paste",
    "Ctrl+C copy selection",
    "Click select",
    "Ctrl+Click toggle",
    "Shift/Alt+Click range",
    "Ctrl+Q exit",
];
/// What separates two entries on one row of the reminder.
const HELP_SEP: &str = " \u{00b7} ";

/// Rows spent above the body: the header. The input's height is asked separately.
pub const CHROME_ROWS: u16 = 1;

/// The fewest rows SPEC's `last cmd | cmd_result` area is given.
///
/// # Invariant
///
/// A floor, not a fixed height: the current command/result pair takes the rows it
/// needs, and `Chrome::command_rows` states that height.
pub const COMMAND_ROWS: u16 = 1;

/// The most of the window the `cmd` area may take, so the panes keep a body.
///
/// # Invariant
///
/// A share rather than a count: `block_size = 0` caps nothing, and an area with no
/// ceiling would push the events out of a window whose whole job is to show them.
const COMMAND_SHARE: u16 = 3;

/// The prompt on the first row; continuation rows pad behind it.
const PREFIX: &str = "> ";
const PREFIX_WIDTH: u16 = 2;

/// The most rows the input box grows to before it scrolls: prose, not a file.
const MAX_INPUT_ROWS: u16 = 8;

/// The narrowest the list is drawn: a mark and a name still have to read.
pub const LIST_MIN: u16 = 6;

pub fn draw(f: &mut Frame, s: &mut Screen) -> Rect {
    let area = f.area();
    let input = input_rows(s.input.text(), area.width, area.height);
    let chunks = areas(area, input, s.panes.chrome(command_width(area)));

    draw_header(f, s, chunks[0]);
    // The body is one split: the session list, then the windows beside it.
    let (list, panes) = body(chunks[1], &s.panes);
    draw_list(f, s, list);
    // The panes borrow the screen mutably: here each scroll offset gets clamped.
    draw_panes(f, s, panes);
    draw_quota(f, s, chunks[2]);
    draw_command(f, s, chunks[3]);
    // Overlays paint over already-drawn windows and never resize their rectangles.
    if let Some(rect) = command_stream_overlay(&s.panes, chunks[1].y, chunks[3])
        && let Some(name) = s.panes.command().map(|pane| pane.name.clone())
    {
        draw_stream_overlay(f, s, &name, rect);
    }
    draw_input(f, s, chunks[4]);
    draw_help(f, chunks[5]);
    if s.completion.is_open()
        && let Some(rect) = completion_rect(s, area, chunks[4])
    {
        draw_completion(f, s, rect);
    }
    // The input area this frame laid out: the caret asks here, not a second
    // computation of the box.
    chunks[4]
}

/// The rows of chrome that exist only when something is drawn in them.
///
/// # Invariant
///
/// One value rather than four arguments: SPEC's rows are positional, and two
/// bare booleans in a row is a call that swaps them silently.
/// See `docs/notes/tui-render.md`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Chrome {
    /// SPEC's `[cmd/cmd_result]` area: the client's command window exists.
    pub command: bool,
    /// The rows that area wants, from the log; the layout decides what it gets.
    pub command_rows: u16,
    /// SPEC's `active_quota` block: the rows it wraps into at the width it is
    /// measured at, and 0 when no reading has arrived.
    pub quota_rows: u16,
}

/// The six parts of SPEC's window, in the order they are drawn.
///
/// # Invariant
///
/// This is the only layout a frame has: the copy, the page height and the mouse
/// all ask here, so what an operator reads is what was on the screen. The help
/// row is reserved before anything else, so it is the last row of any window.
pub fn areas(area: Rect, input_rows: u16, chrome: Chrome) -> Vec<Rect> {
    // The reminder first: on a short window the rest shrinks, so the keys stay.
    let reminder = help_rows(area.width).len() as u16;
    let [rest, help] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(reminder)]).areas(area);
    // SPEC gives this area no `(line)`: a command and its answer take the rows
    // they need, up to a share of the window.
    let command = match chrome.command {
        false => 0,
        true => chrome.command_rows.clamp(
            COMMAND_ROWS,
            (area.height / COMMAND_SHARE).max(COMMAND_ROWS),
        ),
    };
    let mut chunks: Vec<Rect> = Layout::vertical([
        Constraint::Length(1),                 // header
        Constraint::Min(1),                    // session list | windows
        Constraint::Length(chrome.quota_rows), // active_quota
        Constraint::Length(command),           // cmd and its result
        Constraint::Length(input_rows),        // the prompt
    ])
    .split(rest)
    .to_vec();
    chunks.push(help);
    chunks
}

/// The columns the command area wraps at: one short of the window, as it is drawn.
fn command_width(area: Rect) -> usize {
    area.width.saturating_sub(1).max(1) as usize
}

/// The body split into the session list and the windows beside it.
///
/// # Invariant
///
/// The list is as wide as its own content -- the status mark, the brackets, the
/// longest name and one column of air -- so a short name is not padded out with empty
/// screen. It never takes more than half the window: the windows are where the work
/// is read.
pub fn body(area: Rect, panes: &Panes) -> (Rect, Rect) {
    let list = list_width(panes).min(area.width.saturating_sub(1) / 2);
    let list = Rect {
        width: list,
        ..area
    };
    let panes = Rect {
        x: area.x + list.width,
        width: area.width.saturating_sub(list.width),
        ..area
    };
    (list, panes)
}

/// Columns the session list needs: pin, status mark, indent, marker, name, air.
pub fn list_width(panes: &Panes) -> u16 {
    let longest = panes
        .list_rows()
        .iter()
        .chain(panes.marked_rows().iter())
        .map(|row| {
            // The pin and status mark with their spaces are `marker_column`'s first
            // four; a folded row spends one more on its `|`.
            row.marker_column()
                + UnicodeWidthStr::width(row.marker())
                + UnicodeWidthStr::width(row.label.as_str())
                + if row.session { 2 } else { 0 }
        })
        .max()
        .unwrap_or(0);
    // One column of air after the longest row.
    ((longest + 1) as u16).max(LIST_MIN)
}

/// Where one pane is drawn: its header, if it has one, and the rows below it.
#[derive(Debug)]
pub struct Slot {
    pub name: String,
    /// The box a sticky pane is drawn in, and its rows start inside it.
    pub frame: Option<Rect>,
    pub header: Option<Rect>,
    /// SPEC: the one row between the header and the events.
    pub rule: Option<Rect>,
    pub body: Rect,
    /// The opened header drawn over the top of `body`, when expanded.
    pub header_overlay: Option<Rect>,
    /// The expanded streaming widget drawn over the bottom of `body`, when open.
    pub stream_overlay: Option<Rect>,
    /// The history outline's column on the right of `body`, when it is open.
    pub outline: Option<Rect>,
    /// What the header says beside the name.
    pub note: Option<String>,
}

/// A session's name as every area draws it: bracketed, so it reads as a name.
pub fn bracketed(name: &str) -> String {
    format!("[{name}]")
}

/// The windows' columns, with the sticky session taking what an even share leaves.
///
/// # Invariant
///
/// A column that cannot get a cell is not drawn, and `hidden` counts them: a window
/// nobody can read is worse than one that says it is not on screen. The base header
/// is always one row; an opened header overlays its body and never changes `body`.
pub fn pane_slots(area: Rect, panes: &Panes, sticky: Option<&str>) -> (Vec<Slot>, usize) {
    // Only the sessions drawn beside the list: the command line has its own row.
    let events: Vec<&Pane> = panes.of_kind(crate::panes::Kind::Shown).collect();
    if events.is_empty() || area.width == 0 || area.height == 0 {
        return (Vec::new(), 0);
    }
    let n = events.len() as u16;
    // SPEC: the windows are a horizontal split, so the width is what is shared.
    let per = (area.width / n).max(1);
    let extra = area.width.saturating_sub(per * n);

    let mut slots: Vec<Slot> = Vec::with_capacity(events.len());
    let mut x = area.x;
    let mut hidden = 0usize;
    for pane in &events {
        let share = per + u16::from(Some(pane.name.as_str()) == sticky) * extra;
        let left = area.right().saturating_sub(x);
        let width = share.min(left);
        if width == 0 {
            hidden += 1;
            continue;
        }
        let column = Rect {
            x,
            y: area.y,
            width,
            height: area.height,
        };
        x += width;
        slots.push(slot_of(panes, &pane.name, column, sticky));
    }
    // The last drawn window says when the division hid one: a session whose
    // window is missing has to be explained somewhere.
    if hidden > 0
        && let Some(last) = slots.last_mut()
    {
        last.note = Some(match last.note.take() {
            Some(note) => format!("{note} · {hidden} not shown"),
            None => format!("{hidden} not shown"),
        });
    }
    (slots, hidden)
}

/// One session's column: its frame when it is sticky, its header and its rows.
fn slot_of(panes: &Panes, name: &str, column: Rect, sticky: Option<&str>) -> Slot {
    let note = pane_note(panes, name);
    // Framed, not coloured: the box is the mark, and its rows keep their kind.
    let frame = (Some(name) == sticky && column.width > 0 && column.height > 2).then_some(column);
    let inner = match frame {
        Some(frame) => Rect {
            y: frame.y + 1,
            height: frame.height - 2,
            ..frame
        },
        None => column,
    };
    // Base geometry is measured folded: expansion is an overlay, never a resize.
    let rows = match inner.height {
        0 | 1 => 0,
        _ => 1,
    };
    let rule = (rows > 0 && inner.height > rows).then_some(Rect {
        y: inner.y + rows,
        height: 1,
        ..inner
    });
    let used = rows + u16::from(rule.is_some());
    let body = Rect {
        y: inner.y + used,
        height: inner.height.saturating_sub(used),
        ..inner
    };
    // Invariant: the expanded header keeps its own seam row and never resizes `body`.
    let header_overlay = (panes.header_expanded(name) && inner.height > used).then(|| {
        let wanted = pane_header_rows(name, note.as_deref(), inner.width, true).len() as u16;
        let text_rows = wanted.min(inner.height - used).max(1);
        Rect {
            height: text_rows + 1,
            ..inner
        }
    });
    let overlay_rows = panes.streaming_overlay_height(name, body.height as usize);
    let stream_overlay = bottom_overlay(body, overlay_rows, body.y);
    // The outline takes the right columns of the body; the events keep the rest.
    let (body, outline) = match panes.outline_width() {
        0 => (body, None),
        columns => {
            let columns = (columns as u16).min(body.width.saturating_sub(1));
            if columns == 0 || body.height == 0 {
                (body, None)
            } else {
                let events = Rect {
                    width: body.width - columns,
                    ..body
                };
                let outline = Rect {
                    x: body.x + events.width,
                    width: columns,
                    ..body
                };
                (events, Some(outline))
            }
        }
    };
    Slot {
        name: name.to_string(),
        frame,
        header: (rows > 0).then_some(Rect {
            height: rows,
            ..inner
        }),
        rule,
        body,
        header_overlay,
        stream_overlay,
        outline,
        note,
    }
}

/// A rectangle of `height` rows ending at `anchor`'s bottom and never above `min_y`.
///
/// # Invariant
///
/// One rect for drawing and hit-testing: `None` when no row is available, and the
/// returned rect always lies inside `anchor`'s columns.
pub fn bottom_overlay(anchor: Rect, height: usize, min_y: u16) -> Option<Rect> {
    let bottom = anchor.bottom();
    let available = bottom.saturating_sub(min_y) as usize;
    let height = height.min(available);
    (height > 0).then(|| Rect {
        x: anchor.x,
        y: bottom - height as u16,
        width: anchor.width,
        height: height as u16,
    })
}

/// The command pane's expanded streaming overlay, extending over the body above.
pub fn command_stream_overlay(panes: &Panes, body_top: u16, command_area: Rect) -> Option<Rect> {
    let name = &panes.command()?.name;
    let available = command_area.bottom().saturating_sub(body_top) as usize;
    let rows = panes.streaming_overlay_height(name, available);
    bottom_overlay(command_area, rows, body_top)
}

/// What a pane's title says beside the name, as the command layer spelled it.
///
/// # Invariant
///
/// The measurements and the session's own tuning, read from the announcement: a
/// frame cannot say a session runs on something the client was not told.
pub fn pane_note(panes: &Panes, name: &str) -> Option<String> {
    panes
        .listed()
        .iter()
        .find(|listed| listed.name == name)
        .map(|listed| listed.title.clone())
        .filter(|title| !title.is_empty())
}

/// A pane's header, broken into the rows it is drawn on.
///
/// # Invariant
///
/// The one function that decides where a title breaks -- the layout reserves these
/// rows and the frame draws these rows -- and every row it returns fits `width`.
pub fn pane_header_rows(name: &str, note: Option<&str>, width: u16, expanded: bool) -> Vec<String> {
    let text = match note {
        Some(note) if !note.is_empty() => format!("{} {note}", bracketed(name)),
        _ => bracketed(name),
    };
    let room = width.saturating_sub(1).max(1);
    if !expanded {
        // Folded: one row, cut where the column ends. A fold is a line, so no word
        // boundary may decide what it shows.
        return vec![folded_row(&text, width)];
    }
    wrap_words(&text, room)
        .into_iter()
        .enumerate()
        .map(|(at, row)| match at {
            0 => format!("▾{row}"),
            _ => format!(" {row}"),
        })
        .collect()
}

/// The one row a folded header draws: its marker, the title cut where the column ends,
/// and an ellipsis when it was cut.
///
/// # Invariant
///
/// A cut, never a wrap: the row holds the marker and as many columns of the title as
/// the pane has, so two titles break in the same place whatever words they are made
/// of. Wrapping first ends the row at a space -- one column short, sometimes many, and
/// silently, because the row then had nothing left to mark as cut.
fn folded_row(text: &str, width: u16) -> String {
    let keep = (width as usize).saturating_sub(3);
    let mut kept = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let advance = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + advance > keep {
            break;
        }
        kept.push(ch);
        used += advance;
    }
    match kept.len() < text.len() {
        true => format!("▸ {kept}…"),
        false => format!("▸ {kept}"),
    }
}

/// `text` broken into rows: greedy on spaces, and a word wider than the column is
/// cut where it runs out.
fn wrap_words(text: &str, width: u16) -> Vec<String> {
    let width = width.max(1) as usize;
    let mut rows: Vec<String> = Vec::new();
    let mut row = String::new();
    let mut used = 0usize;
    for word in text.split_whitespace() {
        let size = UnicodeWidthStr::width(word);
        if used > 0 && used + 1 + size > width {
            rows.push(std::mem::take(&mut row));
            used = 0;
        }
        if used > 0 {
            row.push(' ');
            used += 1;
        }
        // A word wider than a whole row is cut, because one row cannot hold it.
        let mut rest = word;
        while UnicodeWidthStr::width(rest) > width - used {
            let (head, tail) = split_at_width(rest, width - used);
            row.push_str(&head);
            rows.push(std::mem::take(&mut row));
            used = 0;
            rest = tail;
        }
        row.push_str(rest);
        used += UnicodeWidthStr::width(rest);
    }
    rows.push(row);
    rows
}

/// `text` split where `width` columns end, at a character boundary.
fn split_at_width(text: &str, width: usize) -> (String, &str) {
    let mut used = 0usize;
    for (index, ch) in text.char_indices() {
        let size = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + size > width {
            return (text[..index].to_string(), &text[index..]);
        }
        used += size;
    }
    (text.to_string(), "")
}

/// What a click on the list landed on: the row's name, the pin column, and whether it
/// asked to fold.
///
/// # Invariant
///
/// A row's fold is one gesture with two places to start it and its name is neither:
/// the `|` while folded, and the status mark -- the only column left on a group that
/// is not text -- while expanded, since an expanded row holds no column for a fold.
/// The pin column is the two columns before the status mark, and only a session row
/// has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListHit {
    pub name: String,
    pub fold: bool,
    /// Whether the click landed on a session row's pin column: the mark toggles.
    pub pin: bool,
    /// Whether that session is marked now.
    pub marked: bool,
}

/// Where the list draws its two regions: the scrolling tree and the fixed bottom
/// section of marked sessions.
///
/// # Invariant
///
/// One geometry for the frame and the pointer: the marked section owns the bottom
/// rows -- a rule, then one row per marked session -- and the tree owns everything
/// above it. The section exists only while a session is marked, and leaves the tree
/// at least one row when the list has one. See `docs/notes/tui-render.md`.
pub struct ListAreas {
    /// The scrolling tree, with its own go-to-bottom hint.
    pub scroll: Rect,
    /// The rule between the tree and the marked section, when any session is marked.
    pub rule: Option<Rect>,
    /// The fixed marked section below the tree.
    pub marked: Rect,
}

fn list_areas(panes: &Panes, rect: Rect) -> ListAreas {
    let keys = panes.marked_rows().len();
    let height = rect.height as usize;
    let key_height = match keys {
        0 => 0,
        count => (count + 1).min(height.saturating_sub(1)),
    };
    let scroll = Rect {
        height: rect.height.saturating_sub(key_height as u16),
        ..rect
    };
    if key_height == 0 {
        return ListAreas {
            scroll,
            rule: None,
            marked: Rect {
                y: rect.bottom(),
                height: 0,
                ..rect
            },
        };
    }
    let rule = Rect {
        y: rect.bottom() - key_height as u16,
        height: 1,
        ..rect
    };
    ListAreas {
        scroll,
        rule: Some(rule),
        marked: Rect {
            y: rule.y + 1,
            height: key_height.saturating_sub(1) as u16,
            ..rect
        },
    }
}

/// The session whose row in the list covers `row`, for a click.
///
/// # Invariant
///
/// It reads the same rows `draw_list` writes -- from the list's own offset, and the
/// same two regions -- so a click lands on the name the operator read.
/// See `docs/notes/tui-render.md`.
pub fn list_at(area: Rect, panes: &Panes, column: u16, row: u16) -> Option<ListHit> {
    if !covers(&area, column, row) {
        return None;
    }
    let areas = list_areas(panes, area);
    let cell = (column - area.x) as usize;
    let (hit, below) = if covers(&areas.scroll, column, row) {
        let rows = panes.list_rows();
        let scroll = panes.list().map(|pane| pane.from_bottom()).unwrap_or(0);
        let (start, _end) = list_window(rows.len(), areas.scroll.height as usize, scroll);
        let index = start + (row - areas.scroll.y) as usize;
        (rows.get(index)?, false)
    } else if covers(&areas.marked, column, row) {
        let rows = panes.marked_rows();
        let index = (row - areas.marked.y) as usize;
        (rows.get(index)?, true)
    } else {
        return None;
    };
    Some(ListHit {
        name: hit.name.clone(),
        // The pin column: two columns at the row's left, a session row's alone.
        pin: hit.session && cell < 2,
        marked: hit.marked,
        // The `|`, or the status mark of an expanded group. Both are the frame's own
        // columns. See `docs/notes/tui-render.md`.
        fold: hit.group && !below && (cell < 4 || (hit.collapsed && cell == hit.marker_column())),
    })
}

/// The session whose top bar covers this cell, for a click.
///
/// # Invariant
///
/// The top bar is one target: the header's rows and the seam `Slot::rule` draws under
/// them. No cell of it is the events' -- SPEC's click makes a session sticky from its
/// name and figures, and the fold is the same gesture wherever on the bar it lands, so
/// an operator aims at the title rather than at one marker cell of it.
pub fn header_at(slots: &[Slot], column: u16, row: u16) -> Option<&str> {
    slots
        .iter()
        .find(|slot| {
            slot.header_overlay
                .is_some_and(|overlay| covers(&overlay, column, row))
                || slot.header.is_some_and(|head| covers(&head, column, row))
                || slot.rule.is_some_and(|rule| covers(&rule, column, row))
        })
        .map(|slot| slot.name.as_str())
}

/// The pane that covers screen row `row`, for the wheel and a click.
pub fn pane_at(slots: &[Slot], column: u16, row: u16) -> Option<&str> {
    slots
        .iter()
        .find(|slot| {
            slot.frame.is_some_and(|frame| covers(&frame, column, row))
                || covers(&slot.body, column, row)
                || slot
                    .header_overlay
                    .is_some_and(|rect| covers(&rect, column, row))
                || slot
                    .stream_overlay
                    .is_some_and(|rect| covers(&rect, column, row))
                || slot.header.is_some_and(|head| covers(&head, column, row))
                || slot.rule.is_some_and(|rule| covers(&rule, column, row))
        })
        .map(|slot| slot.name.as_str())
}

/// Whether a cell falls in this rectangle.
///
/// # Invariant
///
/// Both coordinates: the panes are a horizontal split, so a row of the window holds
/// several of them and the column is what says which. Testing the row alone found
/// the leftmost pane for every click. See `docs/notes/tui-render.md`.
pub fn covers(area: &Rect, column: u16, row: u16) -> bool {
    area.height > 0
        && area.width > 0
        && area.y <= row
        && row < area.bottom()
        && area.x <= column
        && column < area.right()
}

/// Rows the input box needs for `text` here, capped so the log keeps three.
pub fn input_rows(text: &str, width: u16, height: u16) -> u16 {
    let rows = layout_input(text, text.len(), content_width(width))
        .rows
        .len() as u16;
    // The floor: three log rows, and a command line counted even when absent.
    let help = help_rows(width).len() as u16;
    let spare = height
        .saturating_sub(CHROME_ROWS + help + COMMAND_ROWS + 3)
        .max(1);
    rows.clamp(1, MAX_INPUT_ROWS.min(spare))
}

/// Columns for text: the prefix on the left, one spare on the right.
fn content_width(width: u16) -> usize {
    width.saturating_sub(PREFIX_WIDTH + 1).max(1) as usize
}

/// One row of the input as it will be drawn, plus where the cursor sits.
struct InputLayout {
    rows: Vec<String>,
    /// The bytes of the text each row holds: the rows are the text, cut.
    spans: Vec<(usize, usize)>,
    cursor_row: usize,
    cursor_col: u16,
}

/// Splits the input into rows: `'\n'` is a hard break, width wraps the rest.
///
/// # Invariant
///
/// The last row always exists, so an empty input, or one ending in a newline,
/// has somewhere for the cursor to sit. See `docs/notes/tui-render.md`.
fn layout_input(text: &str, cursor: usize, width: usize) -> InputLayout {
    let width = width.max(1);
    let cursor = cursor.min(text.len());
    let mut rows: Vec<String> = Vec::new();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut row = String::new();
    let mut row_start = 0usize;
    let mut used = 0usize;
    let mut at_cursor: Option<(usize, u16)> = None;

    for (index, ch) in text.char_indices() {
        if at_cursor.is_none() && index == cursor {
            at_cursor = Some((rows.len(), used as u16));
        }
        if ch == '\n' {
            rows.push(std::mem::take(&mut row));
            spans.push((row_start, index));
            row_start = index + 1;
            used = 0;
            continue;
        }
        let advance = ch.width().unwrap_or(0);
        if used + advance > width && used > 0 {
            rows.push(std::mem::take(&mut row));
            spans.push((row_start, index));
            row_start = index;
            used = 0;
        }
        row.push(ch);
        used += advance;
    }
    rows.push(row);
    spans.push((row_start, text.len()));

    let (cursor_row, cursor_col) = at_cursor.unwrap_or((rows.len() - 1, used as u16));
    InputLayout {
        rows,
        spans,
        cursor_row,
        cursor_col,
    }
}

fn draw_header(f: &mut Frame, s: &Screen, area: Rect) {
    // The bar spans the row: a strip that stops where the text stops reads as
    // a selection. The server comes first.
    let label = s.server_text.clone();
    let mut title = match label {
        Some(label) => format!(" gongga · {label} · {} ", s.status),
        None => format!(" gongga · {} ", s.status),
    };
    let used = UnicodeWidthStr::width(title.as_str()).min(area.width as usize);
    title.push_str(&" ".repeat(area.width as usize - used));
    // Painted by the status's kind: a failure and a fact are not equally urgent.
    let bg = match s.status_kind {
        LineKind::Error => Color::Red,
        LineKind::Warning => Color::Yellow,
        LineKind::Command | LineKind::Result => Color::Green,
        _ => Color::Cyan,
    };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            title,
            Style::default().fg(Color::Black).bg(bg),
        ))),
        area,
    );
}

/// The session list: a pin column, a status mark, then a name bright when it has a
/// window.
///
/// # Invariant
///
/// The status mark is what the announcement says the session is doing, and the name
/// is bright exactly when that session is shown beside the list. Marked sessions are
/// drawn in the fixed section below the rule, which never scrolls.
/// See `docs/notes/tui-render.md`.
fn draw_list(f: &mut Frame, s: &mut Screen, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let areas = list_areas(&s.panes, area);
    let height = areas.scroll.height as usize;
    let total = s.panes.list_rows().len();
    let Some(scroll) = s.panes.list_mut().map(|pane| {
        pane.bound(0, total, height);
        pane.from_bottom()
    }) else {
        return;
    };
    let rows = s.panes.list_rows();
    let (start, end) = list_window(total, height, scroll);
    let drawn: Vec<Line> = rows
        .get(start..end)
        .unwrap_or_default()
        .iter()
        .map(|row| list_line(s, row))
        .collect();
    f.render_widget(Paragraph::new(drawn), areas.scroll);
    if scroll > 0 {
        draw_bottom(f, areas.scroll);
    }
    if let Some(rule) = areas.rule {
        let line = "─".repeat(area.width as usize);
        f.render_widget(Paragraph::new(Line::from(Span::styled(line, dim()))), rule);
    }
    if areas.marked.height == 0 {
        return;
    }
    let marked: Vec<Line> = s
        .panes
        .marked_rows()
        .iter()
        .take(areas.marked.height as usize)
        .map(|row| list_line(s, row))
        .collect();
    f.render_widget(Paragraph::new(marked), areas.marked);
}

/// One list row: its pin column, its status mark, the indent, and its name.
fn list_line(s: &Screen, row: &crate::tree::Row) -> Line<'static> {
    let shown = row.session
        && s.panes
            .get(&row.name)
            .is_some_and(|pane| pane.kind == crate::panes::Kind::Shown);
    let (mark, style) = status_mark(row.mark);
    // The pin column: a star on a marked session, a dot on an unmarked one, and no
    // column at all on a group row.
    let (pin, pin_style) = match (row.session, row.marked) {
        (false, _) => ("  ", dim()),
        (true, true) => ("* ", Style::default().fg(Color::Yellow)),
        (true, false) => ("\u{b7} ", dim()),
    };
    // The indent and the marker are structure: cyan, as every rule is.
    let indent = " ".repeat(row.indent());
    let name = match row.session {
        true => bracketed(&row.label),
        false => row.label.clone(),
    };
    Line::from(vec![
        Span::styled(pin, pin_style),
        Span::styled(format!("{mark} "), style),
        Span::styled(indent, dim()),
        Span::styled(row.marker(), structure()),
        Span::styled(name, if shown { bright() } else { dim() }),
    ])
}

/// A status as one column: what the session is doing, in the space of a letter.
///
/// # Invariant
///
/// One column whatever the word is: a word costs the width of the widest one
/// (`running` is seven). Shape and colour carry different facts -- `●` is work,
/// `…` is a tool wait and `○` is neither, while colour says how much attention the
/// row asks for -- so a mark is legible without its colour. See `docs/notes/tui-render.md`.
fn status_mark(mark: crate::tree::Mark) -> (&'static str, Style) {
    match mark {
        crate::tree::Mark::Running => ("\u{25cf}", Style::default().fg(Color::Green)),
        crate::tree::Mark::Wait => ("\u{2026}", Style::default().fg(Color::Green)),
        crate::tree::Mark::Stopped => ("\u{25cb}", Style::default().fg(Color::Yellow)),
        crate::tree::Mark::Error => (
            "\u{2715}",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        crate::tree::Mark::Idle => ("\u{25cb}", Style::default().fg(Color::Green)),
    }
}

/// How the sticky session is painted where a row is filled for it.
///
/// # Invariant
///
/// One mark -- black on cyan -- on the way back to the newest row; `base` is the
/// area's own look for every other row. A window in the split is framed instead, so
/// its rows keep the look of the kind of event they hold, and the list says what is
/// shown rather than what is sticky. See `docs/notes/tui-render.md`.
fn name_style(sticky: bool, base: Style) -> Style {
    if sticky {
        Style::default().fg(Color::Black).bg(Color::Cyan)
    } else {
        base
    }
}

/// The rows of the list a frame shows: its tail, scrolled up by `scroll`.
///
/// # Invariant
///
/// The frame and the click read the same window, from the same offset, so a click
/// lands on the name the operator saw. See `docs/notes/tui-render.md`.
fn list_window(total: usize, height: usize, scroll: usize) -> (usize, usize) {
    let end = total - scroll.min(total.saturating_sub(height));
    (end.saturating_sub(height), end)
}

/// The way back to the newest row: its text and the one row it covers.
///
/// # Invariant
///
/// One rect for the frame and for the click, so a pointer that lands on the hint
/// gets the hint rather than the session drawn under it. A view too narrow for even
/// the arrow has no hint, and then nothing to click. See `docs/notes/tui-render.md`.
fn bottom_hint(area: Rect) -> Option<(&'static str, Rect)> {
    const FULL: &str = bottom_key!(hint);
    // A narrow view gets the bare arrow: one column fits the list's spare one.
    const SHORT: &str = "\u{2193}";
    let hint = if area.width > UnicodeWidthStr::width(FULL) as u16 {
        FULL
    } else {
        SHORT
    };
    let width = UnicodeWidthStr::width(hint) as u16;
    if area.height == 0 || area.width < width {
        return None;
    }
    let rect = Rect {
        x: area.right() - width,
        y: area.bottom() - 1,
        width,
        height: 1,
    };
    Some((hint, rect))
}

/// The rect the hint covers in `area`, for the pointer.
pub fn bottom_rect(area: Rect) -> Option<Rect> {
    bottom_hint(area).map(|(_, rect)| rect)
}

/// The way back to the newest row, over the last row of something scrolled up.
///
/// # Invariant
///
/// SPEC asks for it exactly when the view is away from its bottom: a button that
/// is always there says nothing about where the view is. See
/// `docs/notes/tui-render.md`.
fn draw_bottom(f: &mut Frame, area: Rect) {
    let Some((hint, rect)) = bottom_hint(area) else {
        return;
    };
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint,
            name_style(true, Style::default()),
        ))),
        rect,
    );
}

/// Which view a bottom hint belongs to.
pub enum BottomTarget {
    /// The session list or a pane's sealed history.
    History(String),
    /// A pane's fixed streaming reservation.
    Streaming(String),
    /// A window's history outline scroll area.
    Outline(String),
}

/// The view whose hint covers this cell: the list's, a history's, a streaming
/// reservation's, or an outline's.
///
/// # Invariant
///
/// Asked before the row it is drawn over: the way back to the newest row must not
/// become a click on the name or the session that holds it. See
/// `docs/notes/tui-render.md`.
pub fn bottom_at(
    slots: &[Slot],
    list: Rect,
    panes: &mut Panes,
    column: u16,
    row: u16,
) -> Option<BottomTarget> {
    let scrolled = panes.list().is_some_and(|pane| pane.from_bottom() > 0);
    if scrolled {
        let areas = list_areas(panes, list);
        if bottom_rect(areas.scroll).is_some_and(|rect| covers(&rect, column, row)) {
            return panes
                .list()
                .map(|pane| BottomTarget::History(pane.name.clone()));
        }
    }
    for slot in slots {
        if let Some(rect) = slot.outline {
            let areas = outline_areas(panes, &slot.name, rect);
            let scrolled = panes.outline_from_bottom(&slot.name) > 0;
            if scrolled && bottom_rect(areas.scroll).is_some_and(|hint| covers(&hint, column, row))
            {
                return Some(BottomTarget::Outline(slot.name.clone()));
            }
        }
        let scrolled = panes
            .get(&slot.name)
            .is_some_and(|pane| pane.from_bottom() > 0);
        let width = slot.body.width.saturating_sub(1).max(1) as usize;
        let height = slot.body.height as usize;
        let scroll = panes.get(&slot.name).map(|pane| pane.offset).unwrap_or(0);
        let (history_height, tail_height) = {
            let split = panes.split(&slot.name, width, height, scroll);
            (split.history_height, split.tail_height)
        };
        let history = Rect {
            height: history_height as u16,
            ..slot.body
        };
        if scrolled && let Some(rect) = bottom_rect(history) {
            if covers(&rect, column, row) {
                return Some(BottomTarget::History(slot.name.clone()));
            }
        }
        if panes.streaming_scrolled(&slot.name, width, tail_height) {
            let tail = Rect {
                y: slot.body.y + history_height as u16,
                height: (height - history_height) as u16,
                ..slot.body
            };
            if let Some(rect) = bottom_rect(tail)
                && covers(&rect, column, row)
            {
                return Some(BottomTarget::Streaming(slot.name.clone()));
            }
        }
    }
    None
}

/// A pane's header: the name, then whatever the title carries beside it.
///
/// # Invariant
///
/// The one place a pane's header is drawn, so a session reads the same whatever
/// else the frame holds; `selected` is [`name_style`]'s fill, which the caller
/// turns off for a pane its frame already marks. See `docs/notes/tui-render.md`.
fn draw_pane_header(
    f: &mut Frame,
    name: &str,
    area: Rect,
    selected: bool,
    note: Option<&str>,
    expanded: bool,
) {
    let style = name_style(selected, dim());
    let rows: Vec<Line> = pane_header_rows(name, note, area.width, expanded)
        .into_iter()
        .map(|row| Line::from(Span::styled(row, style)))
        .collect();
    f.render_widget(Paragraph::new(rows), area);
}

/// SPEC's `active_quota` block: each provider, then what it says is left, side by
/// side and wrapped at the width.
///
/// # Invariant
///
/// Under the command line, present only when a reading has arrived, and painted by
/// each row's own kind: a balance nobody could read is an error, not a fact. The
/// width is the one the block's height was measured at, and the two are one
/// function ([`quota_lines`]), so the box never disagrees with what is drawn into
/// it. See `docs/notes/tui-render.md`.
fn draw_quota(f: &mut Frame, s: &Screen, area: Rect) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let lines = quota_lines(s.panes.quota(), command_width(area));
    if lines.is_empty() {
        return;
    }
    f.render_widget(Paragraph::new(lines), area);
}

/// How many rows SPEC's `active_quota` block wraps into at `width`.
pub fn quota_rows(rows: &[crate::QuotaRow], width: usize) -> u16 {
    // Taller than any window is a number nobody can draw: the frame shows the
    // rows that fit.
    quota_lines(rows, width).len().min(u16::MAX as usize) as u16
}

/// The block's lines: providers side by side, [`QUOTA_GAP`] columns apart, a new
/// line when the next row would not fit.
///
/// # Invariant
///
/// One function for the height and for the drawing, and a wrap happens between two
/// providers, never inside one: a row cut in half says nothing about its provider.
fn quota_lines(rows: &[crate::QuotaRow], width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut current: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for row in rows {
        let len = row.text.chars().count();
        if !current.is_empty() && used + QUOTA_GAP + len > width {
            lines.push(Line::from(std::mem::take(&mut current)));
            used = 0;
        }
        if !current.is_empty() {
            current.push(Span::raw(QUOTA_GAP_TEXT));
            used += QUOTA_GAP;
        }
        current.push(Span::styled(row.text.clone(), style_for(row.kind)));
        used += len;
    }
    if !current.is_empty() {
        lines.push(Line::from(current));
    }
    lines
}

/// The columns between two providers of SPEC's block.
const QUOTA_GAP: usize = 3;

/// What fills those columns.
const QUOTA_GAP_TEXT: &str = " | ";

/// One row of an item: the box's top rule with the item's label, its bottom rule, or
/// a row of its body.
///
/// # Invariant
///
/// The box is two rules and no sides, so every row of it is the full width of the
/// window and the label starts at the window's left edge, where the mark of every
/// folded row starts. The scroll a box keeps is its rows: nothing here moves one, and
/// `box_edge` is not drawn here at all -- it is a region of the wheel, not a column
/// the box gives up. See `docs/notes/tui-render.md`.
fn ruled_row(kind: LineKind, text: &str, rule: crate::log::Rule, width: u16) -> Line<'static> {
    use crate::log::Rule;
    let full = width as usize;
    Line::from(match rule {
        Rule::Free | Rule::Inside => item_row(kind, text).spans,
        Rule::Bottom => vec![Span::styled(
            "\u{2500}".repeat(full),
            Style::default().fg(Color::Cyan),
        )],
        Rule::Top => top_rule(kind, text, full),
        Rule::Separator => vec![Span::styled(
            "\u{2500}".repeat(full),
            Style::default().fg(Color::Cyan),
        )],
    })
}

/// The box's top rule: the item's label, then air and dashes to the box's width.
///
/// # Invariant
///
/// At least one dash, whatever the label's length: a top rule with no dash on it
/// reads like a folded row at the same width.
fn top_rule(kind: LineKind, text: &str, inner: usize) -> Vec<Span<'static>> {
    let (title, _) = split_at_width(text, inner);
    let mut body = item_row(kind, &title);
    let used: usize = body
        .spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum();
    if used < inner {
        let (air, dash) = match inner - used {
            1 => (0, 1),
            fill => (1, fill - 1),
        };
        body.spans.push(Span::styled(
            format!("{}{}", " ".repeat(air), "\u{2500}".repeat(dash)),
            Style::default().fg(Color::Cyan),
        ));
    }
    body.spans
}

/// One row of an item: SPEC's coloured `symbol`, then the quiet gray beside it.
///
/// # Invariant
///
/// The kind's colour is the mark's, and the text after it is the one quiet gray --
/// so that what colour is left for is what the reader came for. An answer's rows are
/// never here: a document styled them, and `shown_row` draws them as they are.
/// See `docs/notes/tui-render.md`.
fn item_row(kind: LineKind, text: &str) -> Line<'static> {
    let mark = kind.mark();
    let rest = match mark.is_empty() {
        true => None,
        false => text.strip_prefix(mark.as_str()),
    };
    match rest {
        Some(rest) => Line::from(vec![
            Span::styled(mark, style_for(kind)),
            Span::styled(rest.to_string(), content_for(kind)),
        ]),
        None => Line::from(Span::styled(text.to_string(), content_for(kind))),
    }
}

/// The ink a kind's own words are written in.
///
/// # Invariant
///
/// The two bodies a reader reads rather than skims -- the operator's words and the
/// answer -- are white; every other body is the kind's mark over the quiet gray. A
/// streamed answer brings its own ink in a document, a paged one is plain text, so
/// the ink is here. See `docs/notes/tui-render.md`.
pub(crate) fn content_for(kind: LineKind) -> Style {
    match kind {
        LineKind::User | LineKind::Assistant => Style::default().fg(Color::White),
        _ => dim(),
    }
}

/// One row of a pane, in the ink the log said it is drawn in.
///
/// # Invariant
///
/// A row a document styled is drawn as it is and nothing else: the runs are the
/// answer, so a break the log made cannot take a run's ink away. Every other row is
/// the kind's mark plus the quiet gray.
fn shown_row(
    kind: LineKind,
    shown: &Shown<'_>,
    rule: crate::log::Rule,
    width: u16,
) -> Line<'static> {
    match shown {
        // Cloned: the frame outlives the borrow of the log it read.
        Shown::Styled(spans) => Line::from(spans.to_vec()),
        Shown::StyledOwned(spans) => Line::from(spans.clone()),
        Shown::Text(text) => ruled_row(kind, text.as_ref(), rule, width),
    }
}

/// Draws every pane: the header that names it, then the rows that fit in its share.
fn draw_panes(f: &mut Frame, s: &mut Screen, area: Rect) {
    let sticky = s.sticky_session.clone();
    let (slots, _hidden) = pane_slots(area, &s.panes, sticky.as_deref());
    for slot in &slots {
        if let Some(frame) = slot.frame {
            // Rules, not a border: a sticky window keeps every column it has.
            f.render_widget(
                Block::default()
                    .borders(Borders::TOP | Borders::BOTTOM)
                    .border_style(Style::default().fg(Color::Cyan)),
                frame,
            );
        }
        if let Some(header) = slot.header {
            let note = slot.note.as_deref();
            // A framed pane is marked by its box; the fill is the fallback.
            let filled = slot.frame.is_none() && Some(slot.name.as_str()) == sticky.as_deref();
            draw_pane_header(f, &slot.name, header, filled, note, false);
        }
        if let Some(rule) = slot.rule {
            draw_seam(f, rule);
        }
        draw_rows(f, s, &slot.name, slot.body);
        if let Some(rect) = slot.outline {
            draw_outline(f, s, &slot.name, rect);
        }
        if let Some(rect) = slot.stream_overlay {
            draw_stream_overlay(f, s, &slot.name, rect);
        }
        if let Some(rect) = slot.header_overlay {
            // Invariant: Clear covers the base seam, so the overlay draws its own below.
            f.render_widget(Clear, rect);
            let text_area = Rect {
                height: rect.height.saturating_sub(1),
                ..rect
            };
            draw_pane_header(
                f,
                &slot.name,
                text_area,
                slot.frame.is_none() && Some(slot.name.as_str()) == sticky.as_deref(),
                slot.note.as_deref(),
                true,
            );
            if text_area.height > 0 {
                draw_seam(
                    f,
                    Rect {
                        y: text_area.y + text_area.height,
                        height: 1,
                        ..rect
                    },
                );
            }
        }
    }
}

/// SPEC: the one-row seam between a header and the events below it.
fn draw_seam(f: &mut Frame, rule: Rect) {
    let line = "─".repeat(rule.width as usize);
    f.render_widget(Paragraph::new(Line::from(Span::styled(line, dim()))), rule);
}

/// One drawn outline node: the transcript row it names, its mark, its label.
pub struct OutlineRow {
    pub index: i64,
    pub marked: bool,
    pub label: String,
}

/// Every node of an outline in turn order: the rows its scroll area draws.
pub fn outline_node_rows(nodes: &[client::protocol::OutlineNode]) -> Vec<OutlineRow> {
    nodes
        .iter()
        .map(|node| OutlineRow {
            index: node.index,
            marked: node.marked,
            label: node.label.clone(),
        })
        .collect()
}

/// The key nodes, newest first: the rows its fixed key section draws.
pub fn outline_key_rows(nodes: &[client::protocol::OutlineNode]) -> Vec<OutlineRow> {
    nodes
        .iter()
        .rev()
        .filter(|node| node.marked)
        .map(|node| OutlineRow {
            index: node.index,
            marked: node.marked,
            label: node.label.clone(),
        })
        .collect()
}

/// The mark column's width: the glyph and its space, before the label.
const OUTLINE_MARK: usize = 2;

/// Where an outline column draws its two regions.
///
/// # Invariant
///
/// One geometry for the frame and the pointer: the key section owns the bottom
/// rows of the column -- a rule, then one row per marked node, newest first -- and
/// the scroll area owns everything above it. The key section exists only while a
/// node is key, and leaves the scroll area at least one row when the column has one.
pub struct OutlineAreas {
    /// The scrolling node list, with its own go-to-bottom hint.
    pub scroll: Rect,
    /// The rule between the scroll area and the key section, when keys exist.
    pub rule: Option<Rect>,
    /// The fixed key section below the scroll area.
    pub keys: Rect,
}

pub fn outline_areas(panes: &Panes, name: &str, rect: Rect) -> OutlineAreas {
    let keys = panes
        .outline_nodes(name)
        .iter()
        .filter(|node| node.marked)
        .count();
    let height = rect.height as usize;
    let key_height = match keys {
        0 => 0,
        count => (count + 1).min(height.saturating_sub(1)),
    };
    let scroll = Rect {
        height: rect.height.saturating_sub(key_height as u16),
        ..rect
    };
    if key_height == 0 {
        return OutlineAreas {
            scroll,
            rule: None,
            keys: Rect {
                y: rect.bottom(),
                height: 0,
                ..rect
            },
        };
    }
    let rule = Rect {
        y: rect.bottom() - key_height as u16,
        height: 1,
        ..rect
    };
    OutlineAreas {
        scroll,
        rule: Some(rule),
        keys: Rect {
            y: rule.y + 1,
            height: key_height.saturating_sub(1) as u16,
            ..rect
        },
    }
}

/// One outline row's text: its mark column, then its label.
fn outline_line(row: &OutlineRow, key: bool, width: usize) -> Line<'static> {
    let glyph = if key || row.marked { "*" } else { "·" };
    let text = format!("{glyph} {}", row.label);
    let (text, _) = split_at_width(&text, width);
    let style = if key || row.marked {
        Style::default().fg(Color::Yellow)
    } else {
        dim()
    };
    Line::from(Span::styled(text, style))
}

/// Draws one window's outline: the scrolling node list, its bottom hint, and the
/// fixed key section below it.
fn draw_outline(f: &mut Frame, s: &mut Screen, name: &str, rect: Rect) {
    let areas = outline_areas(&s.panes, name, rect);
    let nodes = outline_node_rows(s.panes.outline_nodes(name));
    s.panes
        .outline_settle(name, nodes.len(), areas.scroll.height as usize);
    let width = rect.width as usize;
    // The bound is the frame's; read the offset back after settling, as a pane does.
    let scroll = s.panes.outline_scroll_of(name);
    for (at, row) in nodes
        .iter()
        .skip(scroll)
        .take(areas.scroll.height as usize)
        .enumerate()
    {
        let area = Rect {
            y: areas.scroll.y + at as u16,
            height: 1,
            ..rect
        };
        f.render_widget(Paragraph::new(outline_line(row, false, width)), area);
    }
    if s.panes.outline_from_bottom(name) > 0 {
        draw_bottom(f, areas.scroll);
    }
    if let Some(rule) = areas.rule {
        let line = "─".repeat(width);
        f.render_widget(Paragraph::new(Line::from(Span::styled(line, dim()))), rule);
    }
    if areas.keys.height == 0 {
        return;
    }
    let keys = outline_key_rows(s.panes.outline_nodes(name));
    for (at, row) in keys.iter().take(areas.keys.height as usize).enumerate() {
        let area = Rect {
            y: areas.keys.y + at as u16,
            height: 1,
            ..rect
        };
        f.render_widget(Paragraph::new(outline_line(row, true, width)), area);
    }
}

/// The window whose outline column covers this cell, when one does.
pub fn outline_at(slots: &[Slot], column: u16, row: u16) -> Option<&str> {
    slots
        .iter()
        .find(|slot| slot.outline.is_some_and(|rect| covers(&rect, column, row)))
        .map(|slot| slot.name.as_str())
}

/// What a click on an outline row asks: `(window, node index, marked, mark column)`.
///
/// # Invariant
///
/// The mark column toggles the key mark; the label beside it jumps. The fixed key
/// section maps its rows without the scroll offset, the scroll area maps through
/// it. The rule and the bottom hint (answered before this) name no node.
pub fn outline_click(
    slots: &[Slot],
    panes: &Panes,
    column: u16,
    row: u16,
) -> Option<(String, i64, bool, bool)> {
    let slot = slots
        .iter()
        .find(|slot| slot.outline.is_some_and(|rect| covers(&rect, column, row)))?;
    let rect = slot.outline?;
    let areas = outline_areas(panes, &slot.name, rect);
    let mark_column = ((column - rect.x) as usize) < OUTLINE_MARK;
    if covers(&areas.scroll, column, row) {
        let rows = outline_node_rows(panes.outline_nodes(&slot.name));
        let at = (row - areas.scroll.y) as usize + panes.outline_scroll_of(&slot.name);
        let node = rows.get(at)?;
        return Some((slot.name.clone(), node.index, node.marked, mark_column));
    }
    if covers(&areas.keys, column, row) {
        let rows = outline_key_rows(panes.outline_nodes(&slot.name));
        let at = (row - areas.keys.y) as usize;
        let node = rows.get(at)?;
        return Some((slot.name.clone(), node.index, node.marked, mark_column));
    }
    None
}

/// Draws the expanded streaming widget over `rect` without touching base geometry.
fn draw_stream_overlay(f: &mut Frame, s: &mut Screen, name: &str, rect: Rect) {
    if rect.height == 0 {
        return;
    }
    let width = rect.width.saturating_sub(1).max(1) as usize;
    let content_height = (rect.height - 1) as usize;
    let tail = s.panes.streaming_overlay_frame(name, width, content_height);
    let lines: Vec<Line> = tail
        .rows
        .iter()
        .map(|(kind, shown, rule)| shown_row(*kind, shown, *rule, width as u16))
        .collect();
    drop(tail);
    let tail_scrolled = s.panes.streaming_scrolled(name, width, content_height);
    f.render_widget(Clear, rect);
    f.render_widget(Paragraph::new(lines), rect);
    if tail_scrolled {
        draw_bottom(f, rect);
    }
}

/// Draws the current `cmd`/`cmd_result` pair, when the area is split.
fn draw_command(f: &mut Frame, s: &mut Screen, area: Rect) {
    let Some(name) = s.panes.command().map(|pane| pane.name.clone()) else {
        return;
    };
    draw_rows(f, s, &name, area);
}

/// One pane's rows, and the scroll bound it writes back.
fn draw_rows(f: &mut Frame, s: &mut Screen, name: &str, area: Rect) {
    if area.height == 0 {
        return;
    }
    // One column short: a full-width row would otherwise be wrapped again.
    let width = area.width.saturating_sub(1).max(1) as usize;
    // Give history and the streaming widget separate areas, so history cannot push or clip the widget.

    // History and streaming own separate rectangles in every event pane.
    let tail_height = s.panes.streaming_rows(name, width, area.height as usize) as u16;
    let history_area = Rect {
        height: area.height - tail_height,
        ..area
    };
    let widget_area = Rect {
        y: area.y + history_area.height,
        height: tail_height,
        ..area
    };
    let history_height = history_area.height as usize;
    s.panes.adjust_anchor_origin(name, i64::from(area.y));
    let (first, rows) = s.panes.bounds(name, width);
    let Some(pane) = s.panes.get_mut(name) else {
        return;
    };
    pane.settle(first, rows, history_height, width);
    let scroll = pane.offset;
    let scrolled = pane.from_bottom();
    let name = pane.name.clone();
    s.panes
        .remember_anchor(&name, history_height, scroll, i64::from(area.y));
    let split = s.panes.split(&name, width, area.height as usize, scroll);
    let tail_content_height = split.tail_height;
    let history_lines: Vec<Line> = split
        .history
        .rows
        .iter()
        .map(|(kind, shown, rule)| shown_row(*kind, shown, *rule, width as u16))
        .collect();
    let tail_lines: Vec<Line> = split
        .tail
        .rows
        .iter()
        .map(|(kind, shown, rule)| shown_row(*kind, shown, *rule, width as u16))
        .collect();
    drop(split);
    let tail_scrolled = s
        .panes
        .streaming_scrolled(&name, width, tail_content_height);
    f.render_widget(Paragraph::new(history_lines), history_area);
    if widget_area.height > 0 {
        f.render_widget(Paragraph::new(tail_lines), widget_area);
        if tail_scrolled {
            draw_bottom(f, widget_area);
        }
    }
    if scrolled > 0 {
        draw_bottom(f, history_area);
    }
}

/// The rows of the input box a frame shows, from the first one it scrolls to.
fn input_rows_of<'a>(s: &'a Screen, layout: &'a InputLayout, area: Rect) -> Vec<Line<'a>> {
    let height = area.height.max(1) as usize;
    // The box stops at its cap and scrolls, so the cursor never leaves the window.
    let first = (layout.cursor_row + 1).saturating_sub(height);
    let selection = s.input.selection();
    layout
        .rows
        .iter()
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(index, row)| {
            let lead = if index == 0 { PREFIX } else { "  " };
            // The placeholder is not text, so it only fills the first row.
            let body = if index == 0 && s.input.is_empty() {
                vec![Span::styled(s.placeholder.clone(), dim())]
            } else {
                input_body(row, layout, index, selection)
            };
            let mut spans = vec![Span::styled(lead, Style::default().fg(Color::Cyan))];
            spans.extend(body);
            Line::from(spans)
        })
        .collect()
}

/// The text of one input row, with the selected part of it marked.
///
/// # Invariant
///
/// What is marked is the selection's bytes and nothing else, so what the
/// window shows highlighted is exactly what `Alt+C` copies.
fn input_body(
    row: &str,
    layout: &InputLayout,
    index: usize,
    selection: Option<(usize, usize)>,
) -> Vec<Span<'static>> {
    let plain = || vec![Span::raw(row.to_string())];
    let Some((start, end)) = selection else {
        return plain();
    };
    let Some(&(row_start, row_end)) = layout.spans.get(index) else {
        return plain();
    };
    let from = start.max(row_start);
    let to = end.min(row_end);
    if from >= to {
        return plain();
    }
    let mut spans = Vec::new();
    if from > row_start {
        spans.push(Span::raw(row[..from - row_start].to_string()));
    }
    spans.push(Span::styled(
        row[from - row_start..to - row_start].to_string(),
        Style::default().add_modifier(Modifier::REVERSED),
    ));
    if to < row_end {
        spans.push(Span::raw(row[to - row_start..].to_string()));
    }
    spans
}

fn draw_input(f: &mut Frame, s: &Screen, area: Rect) {
    let layout = layout_input(s.input.text(), s.input.cursor(), content_width(area.width));
    let lines = input_rows_of(s, &layout, area);
    // The caller anchors the caret after applying the frame; a position set here
    // would be applied by nobody.
    f.render_widget(Paragraph::new(lines), area);
}

/// SPEC's hot-keys, packed into the rows a window `width` columns wide allows.
///
/// # Invariant
///
/// One binding is never split across two rows: a row that cannot hold the next
/// entry ends before it, and an entry wider than the window keeps a row of its
/// own. The layout and the frame both ask here, so they cannot disagree about how
/// many rows the reminder takes. See `docs/notes/tui-render.md`.
pub fn help_rows(width: u16) -> Vec<String> {
    let width = width.max(1) as usize;
    let mut rows: Vec<String> = Vec::new();
    let mut row = String::new();
    for entry in HELP {
        if row.is_empty() {
            row.push_str(entry);
            continue;
        }
        let grown = UnicodeWidthStr::width(row.as_str())
            + UnicodeWidthStr::width(HELP_SEP)
            + UnicodeWidthStr::width(*entry);
        if grown <= width {
            row.push_str(HELP_SEP);
            row.push_str(entry);
        } else {
            rows.push(std::mem::take(&mut row));
            row.push_str(entry);
        }
    }
    rows.push(row);
    rows
}

/// The reminder, on the window's last rows: the one place a binding is read.
fn draw_help(f: &mut Frame, area: Rect) {
    let rows: Vec<Line> = help_rows(area.width)
        .into_iter()
        .map(|row| Line::from(Span::styled(row, dim())))
        .collect();
    f.render_widget(Paragraph::new(rows), area);
}

/// Where a click in the input box lands, as a byte offset into the text.
///
/// # Invariant
///
/// The offset is a character boundary: the text is cut at it, and a cut inside
/// a character panics.
pub fn input_offset(s: &Screen, area: Rect, column: u16, row: u16) -> Option<usize> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    if row < area.y || row >= area.bottom() || column < area.x || column >= area.right() {
        return None;
    }
    let layout = layout_input(s.input.text(), s.input.cursor(), content_width(area.width));
    let height = area.height.max(1) as usize;
    let first = (layout.cursor_row + 1).saturating_sub(height);
    let index = (row - area.y) as usize + first;
    // The prefix takes the first columns; the rest of the row is the text.
    let target = column.saturating_sub(area.x + PREFIX_WIDTH) as usize;
    Some(offset_in(&layout, index, target)?)
}

/// Where the caret goes when an arrow moves it one drawn row.
///
/// # Invariant
///
/// The rows are the ones `layout_input` cuts and the frame paints, so a wrapped
/// line is several rows to the arrows exactly as it is to the eye; a `None` is
/// a caret already on the first or the last row. See `docs/notes/tui-render.md`.
pub fn caret_row(s: &Screen, area: Rect, up: bool) -> Option<usize> {
    if area.width == 0 {
        return None;
    }
    let layout = layout_input(s.input.text(), s.input.cursor(), content_width(area.width));
    let index = if up {
        layout.cursor_row.checked_sub(1)?
    } else {
        let below = layout.cursor_row + 1;
        if below >= layout.rows.len() {
            return None;
        }
        below
    };
    offset_in(&layout, index, layout.cursor_col as usize)
}

/// The byte offset of column `target` of row `index`; the row's end past its text.
fn offset_in(layout: &InputLayout, index: usize, target: usize) -> Option<usize> {
    let (row_start, row_end) = *layout.spans.get(index)?;
    let text = layout.rows.get(index)?;
    let mut used = 0usize;
    for (offset, ch) in text.char_indices() {
        let advance = ch.width().unwrap_or(0);
        if used + advance > target {
            return Some(row_start + offset);
        }
        used += advance;
    }
    Some(row_end)
}

/// Where the caret goes for this input in this area.
///
/// # Invariant
///
/// The renderer and the window agree on this one function, so a frame that draws
/// the input and a frame that only re-anchors the caret cannot disagree about where
/// it is.
pub fn caret(s: &Screen, area: Rect) -> (u16, u16) {
    let layout = layout_input(s.input.text(), s.input.cursor(), content_width(area.width));
    let height = area.height.max(1) as usize;
    let first = (layout.cursor_row + 1).saturating_sub(height);
    // A row that exactly fills the width puts the cursor past the area: clamp it.
    let x = (area.x + PREFIX_WIDTH + layout.cursor_col).min(area.x + area.width.saturating_sub(1));
    let y = area.y + (layout.cursor_row - first) as u16;
    (x, y)
}

/// Where each visible input row's text ends, as a column to erase from.
///
/// # Invariant
///
/// Every column named is one this frame drew as blank, so erasing there can only
/// take away ink the console wrote itself -- an IME composes into the console, on
/// this row, and a diff cannot see ink it did not put there. See
/// `docs/notes/tui-render.md`.
pub fn input_ends(s: &Screen, area: Rect) -> Vec<(u16, u16)> {
    let area = Rect {
        height: area.height.max(1),
        ..area
    };
    let layout = layout_input(s.input.text(), s.input.cursor(), content_width(area.width));
    let lines = input_rows_of(s, &layout, area);
    lines
        .iter()
        .enumerate()
        .map(|(row, line)| {
            let used: usize = line
                .spans
                .iter()
                .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
                .sum();
            let used = used.min(area.width.saturating_sub(1) as usize);
            (area.y + row as u16, area.x + used as u16)
        })
        .collect()
}

/// The completion popup's rectangle, entirely above `input_area`.
///
/// # Invariant
///
/// One rect for drawing and hit-testing: it never covers the prompt, the help row,
/// or anything above `frame`, and never enters the layout `areas` returns.
pub fn completion_rect(s: &Screen, frame: Rect, input_area: Rect) -> Option<Rect> {
    if !s.completion.is_open() {
        return None;
    }
    let completion = s.completion.popup()?;
    let shown = completion.items.len().min(8);
    let height = (shown + 2).min(input_area.y.saturating_sub(frame.y) as usize);
    let width = 60.min(frame.width);
    if height == 0 || width == 0 {
        return None;
    }
    let x = input_area
        .x
        .min(frame.right().saturating_sub(width).max(frame.x));
    Some(Rect {
        x,
        y: input_area.y - height as u16,
        width,
        height: height as u16,
    })
}

fn draw_completion(f: &mut Frame, s: &Screen, area: Rect) {
    let Some(completion) = s.completion.popup() else {
        return;
    };
    let shown = completion.items.len().min(8);
    // The window follows the selection, or a ninth candidate is highlighted off-screen.
    let start = if shown == 0 {
        0
    } else {
        completion.selected.saturating_sub(shown - 1)
    };
    f.render_widget(Clear, area);

    let items: Vec<ListItem> = completion
        .items
        .iter()
        .enumerate()
        .skip(start)
        .take(shown)
        .map(|(i, c)| {
            let style = if i == completion.selected {
                Style::default().fg(Color::Black).bg(Color::Cyan)
            } else {
                Style::default()
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!(" {:<24}", c.label), style),
                Span::styled(c.detail.clone(), dim()),
            ]))
        })
        .collect();

    // The title names the argument: a value list is never read as another list.
    let title = format!(
        " {} ",
        completion.subject.as_deref().unwrap_or("completions")
    );
    f.render_widget(
        List::new(items).block(
            Block::default()
                .borders(Borders::ALL)
                .title(title)
                .style(Style::default().fg(Color::Cyan)),
        ),
        area,
    );
}

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

/// The ink of a structure rather than of a fact: a group's indent and its marker.
fn structure() -> Style {
    Style::default().fg(Color::Cyan)
}

/// A list row whose session has a window beside it: the list's own two looks.
fn bright() -> Style {
    Style::default().fg(Color::White)
}

/// The ink of each kind's mark: one glyph, and never the text beside it.
///
/// # Invariant
///
/// No two kinds look alike -- colour *and* modifier, because a colour that means
/// two things means neither. The one shared colour is deliberate: the harness's
/// own remarks and the model's thinking are both asides, and italic is what tells
/// the second from the first. See `docs/notes/tui-render.md`.
pub(crate) fn style_for(kind: LineKind) -> Style {
    match kind {
        // The harness about itself: the quietest thing on screen.
        LineKind::System => dim(),
        // What was asked for: purple matches nothing else.
        LineKind::Command => Style::default().fg(Color::Magenta),
        // What the operator typed as prose: pink, the other half of "asked for".
        LineKind::User => Style::default().fg(Color::LightMagenta),
        // The harness talking: cyan, and never the operator's ink.
        LineKind::Inject => Style::default().fg(Color::LightCyan),
        // The answer.
        LineKind::Assistant => Style::default().fg(Color::White),
        // The model thinking: dark gray, italic. Not `Gray`: near-white here.
        LineKind::Reasoning => Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::ITALIC),
        LineKind::ToolCall => Style::default().fg(Color::Yellow),
        LineKind::ToolOutput => Style::default().fg(Color::LightBlue),
        LineKind::ToolError => Style::default().fg(Color::LightRed),
        // A command's answer, and a failure, keep the two ends of the traffic
        // light that already mean "fine" and "look here".
        LineKind::Result => Style::default().fg(Color::Green),
        LineKind::Warning => Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
        LineKind::Error => Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
    }
}
