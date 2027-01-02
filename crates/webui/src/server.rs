//! The page's own HTTP and WebSocket server: one window, one token.
//!
//! See `docs/notes/webui-server.md`.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;
use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::header::{
    CACHE_CONTROL, CONNECTION, CONTENT_TYPE, COOKIE, HOST, ORIGIN, SET_COOKIE, UPGRADE,
};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, watch};

use crate::args::Parsed;
use crate::page;
use crate::token;
use crate::window;

/// The name the page's token cookie answers to.
const COOKIE_NAME: &str = "gongga";

/// Everything a connection reads: the client flags, the token, and the one window.
pub struct State {
    /// The connection flags the client child is started with.
    pub client: client::Args,
    token: String,
    port: u16,
    /// One page owns the client child at a time; a newer attach waits here.
    pub window: Mutex<()>,
    /// Bumped to ask the attached window to leave: the newest page wins.
    epoch: watch::Sender<u64>,
    shutdown: watch::Sender<bool>,
    attached: watch::Sender<bool>,
}

impl State {
    pub fn new(parsed: Parsed, local: SocketAddr, token: String) -> Self {
        let (epoch, _) = watch::channel(0);
        let (shutdown, _) = watch::channel(false);
        let (attached, _) = watch::channel(false);
        Self {
            client: parsed.client,
            token,
            port: local.port(),
            window: Mutex::new(()),
            epoch,
            shutdown,
            attached,
        }
    }

    /// The epoch of the window that is attached now.
    pub fn epoch_now(&self) -> u64 {
        *self.epoch.borrow()
    }

    /// Asks the attached window to leave, and answers the epoch this page claims.
    pub fn kick(&self) -> u64 {
        let next = self.epoch_now().wrapping_add(1);
        self.epoch.send_replace(next);
        next
    }

    /// Told when the epoch moves, so the attached window can leave.
    pub fn epoch_change(&self) -> watch::Receiver<u64> {
        self.epoch.subscribe()
    }

    /// Records that a window is attached, so this process can wait for it to end.
    pub fn attached(&self, now: bool) {
        self.attached.send_replace(now);
    }

    /// Waits until no window is attached.
    pub async fn idle(&self) {
        let mut attached = self.attached.subscribe();
        while *attached.borrow_and_update() {
            if attached.changed().await.is_err() {
                return;
            }
        }
    }

    /// Asks every attached page to leave and nothing else to arrive.
    pub fn stop(&self) {
        self.shutdown.send_replace(true);
    }

    /// Told when this process is leaving.
    pub fn shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    /// Whether a request carries the token this process minted.
    ///
    /// # Invariant
    ///
    /// A request without it answers nothing, whoever it comes from: the page drives
    /// the harness, which is a shell behind a browser. See `docs/notes/webui-server.md`.
    fn authorized(&self, request: &Request<Incoming>) -> bool {
        if let Some(found) = cookie_of(request, COOKIE_NAME)
            && token::matches(found, &self.token)
        {
            return true;
        }
        query_token(request).is_some_and(|found| token::matches(found, &self.token))
    }

    /// Whether a request comes from the page this process serves.
    ///
    /// # Invariant
    ///
    /// The Host must name this port and be a loopback name or an address literal, and a
    /// stated Origin must be that same host: another site's page must not reach the host
    /// through a rebound name. See `docs/notes/webui-server.md`.
    fn same_origin(&self, request: &Request<Incoming>) -> bool {
        let Some(host) = request
            .headers()
            .get(HOST)
            .and_then(|value| value.to_str().ok())
        else {
            return false;
        };
        if !self.allowed_host(host) {
            return false;
        }
        match request
            .headers()
            .get(ORIGIN)
            .and_then(|value| value.to_str().ok())
        {
            None => true,
            Some(origin) => origin == format!("http://{host}"),
        }
    }

    /// Whether `host` is a name this page can be opened through.
    fn allowed_host(&self, host: &str) -> bool {
        let Some((name, port)) = host.rsplit_once(':') else {
            return false;
        };
        if port != self.port.to_string() {
            return false;
        }
        let bare = name.trim_start_matches('[').trim_end_matches(']');
        bare == "localhost" || bare.parse::<std::net::IpAddr>().is_ok()
    }
}

/// The token a request's URL spells, when it spells one.
fn query_token(request: &Request<Incoming>) -> Option<&str> {
    let query = request.uri().query()?;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("t="))
        .filter(|value| !value.is_empty())
}

/// One cookie's value out of a request's `Cookie` header.
fn cookie_of<'a>(request: &'a Request<Incoming>, name: &str) -> Option<&'a str> {
    let header = request.headers().get(COOKIE)?.to_str().ok()?;
    header.split(';').find_map(|part| {
        let (key, value) = part.trim().split_once('=')?;
        (key == name).then_some(value)
    })
}

/// Serves the page until the listener itself fails.
pub async fn serve(listener: TcpListener, state: Arc<State>) -> anyhow::Result<()> {
    loop {
        let (stream, _peer) = listener.accept().await.context("accepting a page")?;
        let state = state.clone();
        tokio::spawn(async move {
            let connection = hyper::server::conn::http1::Builder::new()
                .serve_connection(
                    TokioIo::new(stream),
                    service_fn(move |request| answer(request, state.clone())),
                )
                .with_upgrades();
            if let Err(error) = connection.await {
                eprintln!("gongga-webui: a connection ended in error: {error}");
            }
        });
    }
}

async fn answer(
    request: Request<Incoming>,
    state: Arc<State>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    if request.method() != Method::GET {
        return Ok(described(StatusCode::METHOD_NOT_ALLOWED, "only GET"));
    }
    let path = request.uri().path().to_string();
    if path == "/favicon.ico" {
        return Ok(described(StatusCode::NO_CONTENT, ""));
    }
    if !state.authorized(&request) {
        return Ok(described(
            StatusCode::FORBIDDEN,
            "open the address gongga-webui printed, token included",
        ));
    }
    if path == "/ws" {
        return Ok(upgrade(request, state));
    }
    let Some(asset) = page::asset(path.as_str()) else {
        return Ok(described(StatusCode::NOT_FOUND, "no such file in the page"));
    };
    let cookie = format!(
        "{COOKIE_NAME}={}; HttpOnly; SameSite=Strict; Path=/",
        state.token
    );
    Ok(body(StatusCode::OK, asset.kind, asset.body, Some(&cookie)))
}

/// Answers a WebSocket handshake and hands the socket to a window.
fn upgrade(request: Request<Incoming>, state: Arc<State>) -> Response<Full<Bytes>> {
    if !state.same_origin(&request) {
        return described(
            StatusCode::FORBIDDEN,
            "open the page through the address gongga-webui printed",
        );
    }
    let Some(key) = request
        .headers()
        .get("sec-websocket-key")
        .and_then(|value| value.to_str().ok())
    else {
        return described(StatusCode::BAD_REQUEST, "not a websocket upgrade");
    };
    let accept = tokio_tungstenite::tungstenite::handshake::derive_accept_key(key.as_bytes());
    let upgraded = hyper::upgrade::on(request);
    tokio::spawn(async move {
        match upgraded.await {
            Ok(upgraded) => window::attach(TokioIo::new(upgraded), state).await,
            Err(error) => {
                eprintln!("gongga-webui: a page's socket could not be taken over: {error}")
            }
        }
    });
    let built = Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(CONNECTION, "upgrade")
        .header(UPGRADE, "websocket")
        .header("sec-websocket-accept", accept)
        .body(Full::default());
    match built {
        Ok(response) => response,
        Err(error) => {
            eprintln!("gongga-webui: could not build an upgrade: {error}");
            described(StatusCode::INTERNAL_SERVER_ERROR, "no upgrade")
        }
    }
}

/// One embedded file, never cached: a rebuilt page must be the page served.
fn body(
    status: StatusCode,
    kind: &str,
    text: &'static str,
    cookie: Option<&str>,
) -> Response<Full<Bytes>> {
    let mut builder = Response::builder()
        .status(status)
        .header(CONTENT_TYPE, kind)
        .header(CACHE_CONTROL, "no-store");
    if let Some(cookie) = cookie {
        builder = builder.header(SET_COOKIE, cookie);
    }
    match builder.body(Full::from(Bytes::from_static(text.as_bytes()))) {
        Ok(response) => response,
        Err(_) => Response::new(Full::default()),
    }
}

fn described(status: StatusCode, text: &'static str) -> Response<Full<Bytes>> {
    body(status, "text/plain; charset=utf-8", text, None)
}
