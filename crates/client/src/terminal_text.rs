//! Printable text for a terminal front-end.
//!
//! # Invariant
//!
//! Transcript data never carries terminal controls. Ratatui drops an ESC grapheme
//! but would draw the rest of its CSI sequence as literal text, so an external copy
//! would contain fragments such as `[31m`. Parsing is streaming because a sequence
//! may cross any number of deltas.

use anstyle_parse::{Parser, Perform};

/// Removes terminal control sequences while preserving printable text.
pub fn terminal_text(text: &str) -> String {
    TerminalText::default().push(text)
}

/// A streaming terminal-control stripper for one text body.
#[derive(Default)]
pub struct TerminalText {
    parser: Parser,
}

impl TerminalText {
    /// Returns the printable part of the next delta.
    pub fn push(&mut self, text: &str) -> String {
        let mut plain = Plain(String::new());
        for byte in text.bytes() {
            self.parser.advance(&mut plain, byte);
        }
        plain.0
    }
}

struct Plain(String);

impl Perform for Plain {
    fn print(&mut self, ch: char) {
        self.0.push(ch);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => self.0.push('\n'),
            b'\t' => self.0.push('\t'),
            _ => {}
        }
    }
}
