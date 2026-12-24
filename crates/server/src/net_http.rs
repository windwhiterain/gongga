//! Loopback HTTP/1.1 command door; UDP carries state sync.
//!
//! See `docs/notes/ptc-http-cmd-plan.md`.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::server::conn::http1::Builder;
use hyper::{Method, Request, Response, StatusCode, body::Incoming, header, service::service_fn};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use serde_json::json;
use tokio::net::{TcpListener, TcpStream};

use crate::bus::EventBus;
use crate::commands::{Dispatch, Origin, dispatch as run_command};
use crate::config::Config;

#[derive(Deserialize)]
struct CommandRequest {
    name: String,
    args: protocol::Args,
    skill: Option<String>,
}

struct State {
    cfg: Arc<Config>,
    dispatch: Arc<Dispatch>,
    http: SocketAddr,
    /// UDP clients seed ids from time and pid; server doors use the high half.
    next_command_id: AtomicU64,
}

pub async fn serve_http(
    cfg: Arc<Config>,
    listener: TcpListener,
    dispatch: Arc<Dispatch>,
    _bus: EventBus,
) -> anyhow::Result<()> {
    let http = listener.local_addr()?;
    tracing::info!(%http, "gongga server listening (HTTP)");
    let state = Arc::new(State {
        cfg,
        dispatch: dispatch.clone(),
        http,
        next_command_id: AtomicU64::new(1 << 63),
    });

    loop {
        let accepted = tokio::select! {
            _ = dispatch.shutdown.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        let (stream, _) = accepted?;
        let state = state.clone();
        let dispatch = dispatch.clone();
        tokio::spawn(async move {
            if let Err(e) = serve_connection(stream, state, dispatch).await {
                tracing::debug!(error = %e, "HTTP connection closed");
            }
        });
    }
    Ok(())
}

async fn serve_connection(
    stream: TcpStream,
    state: Arc<State>,
    dispatch: Arc<Dispatch>,
) -> anyhow::Result<()> {
    let peer = stream.peer_addr().ok();
    let io = TokioIo::new(stream);
    let shutdown = dispatch.shutdown.clone();
    let builder = Builder::new();
    let connection = builder.serve_connection(
        io,
        service_fn(move |request| {
            let state = state.clone();
            let dispatch = dispatch.clone();
            async move { Ok::<_, Infallible>(route(request, peer, state, dispatch).await) }
        }),
    );
    tokio::pin!(connection);
    tokio::select! {
        result = &mut connection => result.map_err(|e| anyhow::anyhow!("{e}"))?,
        _ = shutdown.cancelled() => {
            connection.as_mut().graceful_shutdown();
        }
    }
    Ok(())
}

async fn route(
    request: Request<Incoming>,
    peer: Option<SocketAddr>,
    state: Arc<State>,
    dispatch: Arc<Dispatch>,
) -> Response<Full<Bytes>> {
    let authorized = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|given| crate::net::key_matches(given, &state.cfg.key));
    if !authorized {
        return json_response(
            StatusCode::UNAUTHORIZED,
            &json!({
                "ok": false,
                "message": "wrong key",
            }),
        );
    }

    match (request.method(), request.uri().path()) {
        (&Method::GET, "/hello") => hello(state).await,
        (&Method::POST, "/cmd") => command(request, peer, state, dispatch).await,
        _ => json_response(
            StatusCode::NOT_FOUND,
            &json!({
                "ok": false,
                "message": "no HTTP command route",
            }),
        ),
    }
}

async fn hello(state: Arc<State>) -> Response<Full<Bytes>> {
    let commands = state.dispatch.offered_catalog().await;
    json_response(
        StatusCode::OK,
        &json!({
            "ok": true,
            "server": crate::net::server_info(&state.cfg, &state.dispatch),
            "commands": commands,
            "http": state.http.to_string(),
        }),
    )
}

async fn command(
    request: Request<Incoming>,
    peer: Option<SocketAddr>,
    state: Arc<State>,
    dispatch: Arc<Dispatch>,
) -> Response<Full<Bytes>> {
    let Some(peer) = peer else {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({
                "ok": false,
                "message": "could not identify the HTTP peer",
            }),
        );
    };
    let label = match header_word(&request, "x-gongga-label") {
        Ok(value) => value.unwrap_or_else(|| "http".to_string()),
        Err(message) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &json!({"ok": false, "message": message}),
            );
        }
    };
    let session = match header_word(&request, "x-gongga-session") {
        Ok(value) => value.filter(|value| !value.trim().is_empty()),
        Err(message) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &json!({"ok": false, "message": message}),
            );
        }
    };
    let body = match request.into_body().collect().await {
        Ok(body) => body.to_bytes(),
        Err(e) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &json!({
                    "ok": false,
                    "message": format!("could not read command body: {e}"),
                }),
            );
        }
    };
    let request = match serde_json::from_slice::<CommandRequest>(&body) {
        Ok(request) => request,
        Err(e) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &json!({
                    "ok": false,
                    "message": format!("malformed command: {e}"),
                }),
            );
        }
    };
    let cmd = protocol::Cmd {
        name: request.name,
        args: request.args,
        skill: request.skill,
    };
    let origin = Origin::Client {
        label,
        peer,
        session,
        parent: None,
    };
    let outcome = run_command(&dispatch, &cmd, &origin).await;
    let command_id = state.next_command_id.fetch_add(1, Ordering::Relaxed);
    crate::net::persist_command(&dispatch, command_id, &cmd, &origin, &outcome);
    let rows = outcome
        .events
        .into_iter()
        .map(|(index, event)| json!({"index": index, "event": event}))
        .collect::<Vec<_>>();
    tracing::info!(
        peer = %peer,
        command = %cmd.name,
        session = cmd.args.word("session").unwrap_or("-"),
        ok = outcome.ok,
        "HTTP command ran"
    );
    json_response(
        StatusCode::OK,
        &json!({
            "ok": outcome.ok,
            "message": outcome.message,
            "data": outcome.data,
            "rows": rows,
        }),
    )
}

fn header_word(request: &Request<Incoming>, name: &str) -> Result<Option<String>, String> {
    request
        .headers()
        .get(name)
        .map(|value| {
            value
                .to_str()
                .map(str::to_string)
                .map_err(|_| format!("{name} is not valid text"))
        })
        .transpose()
}

fn json_response(status: StatusCode, value: &serde_json::Value) -> Response<Full<Bytes>> {
    match serde_json::to_vec(value) {
        Ok(body) => Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::from(body)))
            .unwrap_or_else(|_| {
                plain_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "could not build response",
                )
            }),
        Err(e) => plain_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("could not encode response: {e}"),
        ),
    }
}

fn plain_response(status: StatusCode, message: &str) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Full::new(Bytes::copy_from_slice(message.as_bytes())))
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new())))
}
