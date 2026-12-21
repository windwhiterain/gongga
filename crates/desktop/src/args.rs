//! Desktop command-line flags, sharing the client's connection vocabulary.
//!
//! See `docs/notes/desktop-main.md`.

use std::ffi::OsString;

use anyhow::{Context, ensure};
use clap::{Arg, CommandFactory, FromArgMatches};

use client::Args;

pub struct Parsed {
    pub client: Args,
}

pub fn parse(extra: &[String]) -> anyhow::Result<Parsed> {
    let matches = Args::command()
        .name("gongga-desktop")
        .bin_name("gongga-desktop")
        .about("Gongga harness native desktop front-end")
        .version(client::protocol::version_line())
        .arg(
            Arg::new("instance")
                .long("instance")
                .value_name("NAME")
                .help("Keep this window's settings in <client-home>/<NAME>"),
        )
        .try_get_matches_from(
            std::iter::once(OsString::from("gongga-desktop"))
                .chain(extra.iter().map(|value| OsString::from(value))),
        )
        .context("reading the desktop command line")?;
    let mut client = <Args as FromArgMatches>::from_arg_matches(&matches)
        .context("reading the client's own flags")?;
    if let Some(name) = matches.get_one::<String>("instance") {
        ensure!(
            plain_name(name),
            "--instance takes a plain name, not a path"
        );
        let base = client::client_home_of(&client);
        client.conn.client_home = Some(base.join(name));
    }
    ensure!(client.command.is_none(), "a command belongs to gongga-cli");
    Ok(Parsed { client })
}

fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains(':')
}
