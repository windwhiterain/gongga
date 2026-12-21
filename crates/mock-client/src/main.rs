//! `gongga-mock-client`: the stand-in a window is driven by when no server is wanted.
//!
//! # Invariant
//!
//! The same two pipes a real client uses: JSON Lines frames on stdout, intents read from stdin. A window cannot distinguish this program from `gongga-client`.
//!
//! The script is one directive per line: `#` comments, `#wait <ms>` pauses, and any other line is a frame forwarded unchanged.

use std::io::{BufRead, BufReader, Read, Write};

fn main() -> std::process::ExitCode {
    // The script comes only from the environment, never the real client's arguments.
    let script = match std::env::var("GONGGA_MOCK_SCRIPT") {
        Ok(path) => path,
        Err(_) => {
            eprintln!("gongga-mock-client: set GONGGA_MOCK_SCRIPT to the script to replay");
            return std::process::ExitCode::from(2);
        }
    };
    // Read and drop intents. This also keeps the stand-in alive after its last frame until stdout closes.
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
    // Ended stdout tells the window the client is gone. A replay outlives its last frame until the window closes the pipe.
    let _ = std::io::stdin().read_to_string(&mut sink);
    let _ = out.flush();
    std::process::ExitCode::SUCCESS
}
