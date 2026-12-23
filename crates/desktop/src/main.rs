//! `gongga-desktop`: the Rune window and its direct client child.
//!
//! See `docs/notes/desktop-main.md`.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod args;
mod chrome;
mod ink;
mod model;
mod pipe;
mod session_list;
mod state;
mod transcript;
mod view;

use std::process::ExitCode;

use rune::{App, AppSpec};

fn main() -> ExitCode {
    #[cfg(windows)]
    attach_parent_console();
    if args::help_requested() {
        print!("{}", args::help());
        return ExitCode::SUCCESS;
    }
    if args::version_requested() {
        println!("{}", client::protocol::version_line());
        return ExitCode::SUCCESS;
    }
    let client_args = match args::parse(rune::extra_args()) {
        Ok(parsed) => parsed.client,
        Err(error) => {
            eprintln!("gongga-desktop: {error:#}");
            return ExitCode::from(2);
        }
    };

    let mut spec = AppSpec::without_init("Gongga", (1360.0, 860.0), view::root);
    spec.min_size = Some((900.0, 600.0));
    spec.setup = Some(state::setup);
    spec.poll = Some(state::poll);

    let app: App<state::State> = spec
        .with_state(state::State::new(client_args))
        .on_key_capture(state::on_key_capture)
        .on_quit_request(state::on_quit_request)
        .window_options(rune::WindowOptions::default().min_size((900.0, 600.0)));
    match app.try_run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gongga-desktop: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // Safety: AttachConsole takes only a process selector and borrows no Rust memory.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}
