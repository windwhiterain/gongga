//! `gongga-mock-client`: the stand-in a window is driven by when no server is wanted.
//!
//! # Invariant
//!
//! The same two pipes a real client uses: JSON Lines frames on stdout, intents read from stdin. A window cannot distinguish this program from `gongga-client`.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, Mutex};

type Writer = Arc<Mutex<std::io::BufWriter<std::io::Stdout>>>;
type Replies = Arc<Mutex<VecDeque<serde_json::Value>>>;

fn write_line(writer: &Writer, line: &str) -> bool {
    let mut out = match writer.lock() {
        Ok(out) => out,
        Err(poisoned) => poisoned.into_inner(),
    };
    if writeln!(out, "{line}").is_err() {
        return false;
    }
    out.flush().is_ok()
}

fn main() -> std::process::ExitCode {
    if let Ok(path) = std::env::var("GONGGA_MOCK_PID_FILE") {
        let _ = std::fs::write(path, std::process::id().to_string());
    }
    // The script comes only from the environment, never the real client's arguments.
    let script = match std::env::var("GONGGA_MOCK_SCRIPT") {
        Ok(path) => path,
        Err(_) => {
            eprintln!("gongga-mock-client: set GONGGA_MOCK_SCRIPT to the script to replay");
            return std::process::ExitCode::from(2);
        }
    };
    let content = match std::fs::read_to_string(&script) {
        Ok(content) => content,
        Err(error) => {
            eprintln!("gongga-mock-client: {script}: {error}");
            return std::process::ExitCode::from(2);
        }
    };
    let mut replies = VecDeque::new();
    for line in content.lines() {
        if let Some(json) = line.trim().strip_prefix("#reply ") {
            if let Ok(value) = serde_json::from_str(json) {
                replies.push_back(value);
            }
        }
    }
    let log_file = std::env::var("GONGGA_MOCK_INTENT_LOG")
        .ok()
        .and_then(|path| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .ok()
        });
    let writer: Writer = Arc::new(Mutex::new(std::io::BufWriter::new(std::io::stdout())));
    let replies: Replies = Arc::new(Mutex::new(replies));
    let reader_writer = writer.clone();
    let reader = std::thread::spawn(move || {
        let mut log_file = log_file;
        let lines = BufReader::new(std::io::stdin()).lines();
        for line in lines {
            let Ok(line) = line else { break };
            if let Some(log) = log_file.as_mut() {
                let _ = writeln!(log, "{line}").and_then(|_| log.flush());
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if value.get("intent").and_then(|v| v.as_str()) != Some("fetch_path") {
                continue;
            }
            let request = value.get("request").and_then(|v| v.as_u64()).unwrap_or(0);
            let reply = {
                let mut queue = match replies.lock() {
                    Ok(queue) => queue,
                    Err(poisoned) => poisoned.into_inner(),
                };
                queue.pop_front()
            };
            if let Some(mut reply) = reply {
                if let Some(object) = reply.as_object_mut() {
                    object.insert("request".to_string(), serde_json::json!(request));
                }
                if let Ok(encoded) = serde_json::to_string(&reply)
                    && !write_line(&reader_writer, &encoded)
                {
                    break;
                }
            }
        }
    });

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') && !trimmed.starts_with("#wait") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("#wait") {
            let millis: u64 = rest.trim().parse().unwrap_or(0);
            std::thread::sleep(std::time::Duration::from_millis(millis));
            continue;
        }
        if !write_line(&writer, trimmed) {
            break;
        }
    }
    if reader.join().is_err() {
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
