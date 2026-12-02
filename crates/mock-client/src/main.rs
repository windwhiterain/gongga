//! `gongga-mock-client`: the stand-in a window is driven by when no server is wanted.
//!
//! # Invariant
//!
//! The same two pipes a real client uses, and nothing else: frames as JSON Lines on
//! stdout, intents read from stdin until it closes. A window cannot tell this program
//! from `gongga-client`, so every drawing path and every gesture is exercised as it
//! is in a live session -- with no endpoint, no server home, no model and no waiting
//! on anything but the script.
//!
//! The script is a text file, one directive per line:
//!
//! ```text
//! # a comment
//! #wait 40                       -- pause 40 ms before the next line
//! {"type":"Layout","layout":...}  -- one frame, written verbatim
//! ```
//!
//! A line that is not a directive is a frame and is forwarded unchanged, so a script
//! is written in the wire's own words rather than in a second vocabulary.

use std::io::{BufRead, BufReader, Read, Write};

fn main() -> std::process::ExitCode {
    // The script comes from the environment and nowhere else: this program is
    // started exactly as the real client is, with that client's own arguments, so
    // an argument is not a place it can look for a path of its own.
    let script = match std::env::var("GONGGA_MOCK_SCRIPT") {
        Ok(path) => path,
        Err(_) => {
            eprintln!("gongga-mock-client: set GONGGA_MOCK_SCRIPT to the script to replay");
            return std::process::ExitCode::from(2);
        }
    };
    // Intents are read and dropped: the window's side of the conversation is not
    // this program's subject. The same read is what keeps the stand-in alive after
    // its last frame, because an ended stdout is the window reading "client gone".
    let mut sink = String::new();

    let file = match std::fs::File::open(&script) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("gongga-mock-client: {script}: {error}");
            return std::process::ExitCode::from(2);
        }
    };
    let mut out = std::io::stdout().lock();
    for line in BufReader::new(file).lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                eprintln!("gongga-mock-client: {script}: {error}");
                return std::process::ExitCode::FAILURE;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') && !trimmed.starts_with("#wait") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("#wait") {
            let millis: u64 = rest.trim().parse().unwrap_or(0);
            std::thread::sleep(std::time::Duration::from_millis(millis));
            continue;
        }
        if writeln!(out, "{trimmed}").is_err() || out.flush().is_err() {
            // The window went away: so does the client.
            return std::process::ExitCode::SUCCESS;
        }
    }
    // The window reads an ended stdout as the client going away, so the script's end
    // is a pause, not an exit: the stand-in stays until the window itself closes the
    // pipe. A replay must outlive the last frame it wrote.
    let _ = std::io::stdin().read_to_string(&mut sink);
    let _ = out.flush();
    std::process::ExitCode::SUCCESS
}
