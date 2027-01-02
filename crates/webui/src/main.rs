//! `gongga-webui`: the phone page, one window at a time.
//!
//! See `docs/notes/webui-main.md`.

mod args;
mod page;
mod server;
mod token;
mod window;

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;

use anyhow::Context;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let parsed = args::parse()?;
    let bind = parsed.bind;
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    let local = listener.local_addr().context("reading the bound address")?;
    let minted = token::mint();
    let state = Arc::new(server::State::new(parsed, local, minted.clone()));
    for url in addresses(local, &minted) {
        println!("gongga-webui: {url}");
    }
    tokio::select! {
        result = server::serve(listener, state.clone()) => result,
        _ = tokio::signal::ctrl_c() => {
            state.stop();
            state.idle().await;
            Ok(())
        }
    }
}

/// The addresses a page can open, the token included.
///
/// # Invariant
///
/// An address without the token answers nothing, so printing the whole URL is the one
/// way a person learns what to open. See `docs/notes/webui-main.md`.
fn addresses(local: SocketAddr, token: &str) -> Vec<String> {
    let port = local.port();
    if !local.ip().is_unspecified() {
        return vec![format!("http://{}:{port}/?t={token}", local.ip())];
    }
    let mut out = vec![format!("http://127.0.0.1:{port}/?t={token}")];
    if let Some(ip) = lan_ip() {
        out.push(format!("http://{ip}:{port}/?t={token}"));
    }
    out
}

/// This machine's address on the route it would take to the outside world.
///
/// # Invariant
///
/// The socket sends no datagram: `connect` on UDP only picks the route.
fn lan_ip() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() => Some(ip),
        _ => None,
    }
}
