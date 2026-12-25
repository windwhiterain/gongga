//! Loopback HTTP/1.1 command door; UDP carries state sync.
//!
//! See `docs/notes/ptc-http-cmd-plan.md`.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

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

/// One request a peer runner forwarded, waiting for its answer.
pub(crate) struct PeerRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
    answer: tokio::sync::oneshot::Sender<(u16, String)>,
}

/// The queue a peer runner's request waits in: the transport reader never waits for a command.
static PEER_QUEUE: OnceLock<tokio::sync::mpsc::UnboundedSender<PeerRequest>> = OnceLock::new();

/// Hands one peer runner request to the answer queue and returns its answer's receiver.
pub(crate) fn submit_peer(
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
) -> Option<tokio::sync::oneshot::Receiver<(u16, String)>> {
    let queue = PEER_QUEUE.get()?;
    let (answer, receiver) = tokio::sync::oneshot::channel();
    queue
        .send(PeerRequest {
            method,
            path,
            headers,
            body,
            answer,
        })
        .ok()?;
    Some(receiver)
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
    let (peer_queue, mut peer_requests) = tokio::sync::mpsc::unbounded_channel::<PeerRequest>();
    let _ = PEER_QUEUE.set(peer_queue);
    let answer_state = state.clone();
    tokio::spawn(async move {
        while let Some(request) = peer_requests.recv().await {
            let state = answer_state.clone();
            tokio::spawn(async move {
                let answer = answer_peer(
                    &state,
                    &request.method,
                    &request.path,
                    &request.headers,
                    &request.body,
                )
                .await;
                let _ = request.answer.send(answer);
            });
        }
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
    _dispatch: Arc<Dispatch>,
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
        (&Method::POST, "/cmd") => command(request, peer, state).await,
        _ => json_response(
            StatusCode::NOT_FOUND,
            &json!({
                "ok": false,
                "message": "no HTTP command route",
            }),
        ),
    }
}

async fn hello_value(state: &State) -> serde_json::Value {
    let commands = state.dispatch.offered_catalog().await;
    json!({
        "ok": true,
        "server": crate::net::server_info(&state.cfg, &state.dispatch),
        "commands": commands,
        "http": state.http.to_string(),
    })
}

async fn hello(state: Arc<State>) -> Response<Full<Bytes>> {
    json_response(StatusCode::OK, &hello_value(&state).await)
}

async fn command(
    request: Request<Incoming>,
    peer: Option<SocketAddr>,
    state: Arc<State>,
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
    let origin = Origin::Client {
        label,
        peer,
        session,
        parent: None,
    };
    let answer = command_answer(&state, request, origin).await;
    json_response(StatusCode::OK, &answer)
}

/// Runs one parsed command from an HTTP command door and answers its JSON body.
///
/// # Invariant
///
/// The one place an HTTP command runs, so the local door and the peer's runner door
/// cannot answer differently: the same dispatch, the same persisted command row, the
/// same `{ok, message, data, rows}` object.
async fn command_answer(
    state: &State,
    request: CommandRequest,
    origin: Origin,
) -> serde_json::Value {
    let cmd = protocol::Cmd {
        name: request.name,
        args: request.args,
        skill: request.skill,
    };
    let outcome = run_command(&state.dispatch, &cmd, &origin).await;
    let command_id = state.next_command_id.fetch_add(1, Ordering::Relaxed);
    crate::net::persist_command(&state.dispatch, command_id, &cmd, &origin, &outcome);
    let rows = outcome
        .events
        .into_iter()
        .map(|(index, event)| json!({"index": index, "event": event}))
        .collect::<Vec<_>>();
    tracing::info!(
        origin = %origin.describe(),
        command = %cmd.name,
        session = cmd.args.word("session").unwrap_or("-"),
        ok = outcome.ok,
        "HTTP command ran"
    );
    json!({
        "ok": outcome.ok,
        "message": outcome.message,
        "data": outcome.data,
        "rows": rows,
    })
}

/// Answers one HTTP request a peer runner forwarded from its loopback door.
///
/// # Invariant
///
/// The runner already checked the door's connection token; these are the same two
/// routes and answer objects the local door gives. A malformed request is the JSON
/// 400, an unknown route the JSON 404, and a server whose door never started 503.
async fn answer_peer(
    state: &State,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: &str,
) -> (u16, String) {
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
    };
    match (method, path) {
        ("GET", "/hello") => (
            StatusCode::OK.as_u16(),
            serde_json::to_string(&hello_value(state).await).unwrap_or_default(),
        ),
        ("POST", "/cmd") => {
            let request: CommandRequest = match serde_json::from_str(body) {
                Ok(request) => request,
                Err(e) => {
                    return (
                        StatusCode::BAD_REQUEST.as_u16(),
                        serde_json::to_string(&json!({
                            "ok": false,
                            "message": format!("malformed command: {e}"),
                        }))
                        .unwrap_or_default(),
                    );
                }
            };
            let label = header("x-gongga-label").unwrap_or_else(|| "http".to_string());
            let session = header("x-gongga-session").filter(|value| !value.trim().is_empty());
            let origin = Origin::Peer { label, session };
            let answer = command_answer(state, request, origin).await;
            (
                StatusCode::OK.as_u16(),
                serde_json::to_string(&answer).unwrap_or_default(),
            )
        }
        _ => (
            StatusCode::NOT_FOUND.as_u16(),
            serde_json::to_string(&json!({
                "ok": false,
                "message": "no HTTP command route",
            }))
            .unwrap_or_default(),
        ),
    }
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
