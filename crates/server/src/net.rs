//! UDP listener, connection demultiplexing, and per-client dispatch.
//!
//! See `docs/notes/server-net.md`.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use protocol::{
    self, ChannelError, ClientInfo, ClientMessage, Event, ServerInfo, ServerMessage,
    ToolAnswerEvent, ToolStream, decode_client, encode_server,
    frame::{Flags, Frame},
};
use tokio::net::UdpSocket;
use tokio::sync::{Notify, mpsc};

use crate::bus::EventBus;
use crate::commands::{
    Dispatch, Origin, Outcome, dispatch, trajectory_session, writes_harness_state,
};
use crate::config::Config;
use crate::store::Kind;

const FRAME_QUEUE: usize = 512;

/// How often a stopping server checks for the shutdown, while still serving a window.
const DRAIN_TICK: Duration = Duration::from_millis(100);

/// A send that waits this long is a client that stopped reading, not a queued burst.
const SLOW_SEND: Duration = Duration::from_millis(250);
/// How long a new peer has to present its key before being dropped.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// One connected peer; `conn_id` keeps release from evicting a newer connection.
struct Peer {
    tx: mpsc::Sender<Frame>,
    conn_id: u32,
}

/// One command of one connection, either running or waiting its turn.
struct Queued {
    id: u64,
    cmd: protocol::Cmd,
    /// Who asked, kept for the queue: a recorded act has to name the asker.
    origin: Origin,
    /// When the datagram was read: the wait a slow answer is told apart by.
    arrived: std::time::Instant,
}

/// One connection's own stream: what it watches, and the numbers it has sent.
///
/// # Invariant
///
/// `pos` steps once per event forwarded here, never per event published: a watch
/// filters without holing the stream. `seen` is the last global delta accounted
/// for, initialized at subscribe because earlier deltas never reach this
/// receiver; a snapshot's global `as_of` is translated against it. Shared with
/// the command runner, which numbers snapshot answers on this stream.
struct ConnStream {
    pos: u64,
    seen: u64,
    watched: HashSet<String>,
    closed: bool,
}

/// The connection's own position for a snapshot read at global position `global`.
///
/// # Invariant
///
/// Waits until the forwarder has processed that global position, so the number
/// returned counts every forwarded event the snapshot already accounts for. A
/// closed connection answers its last position: the send that follows fails.
async fn local_as_of(stream: &Mutex<ConnStream>, wake: &Notify, global: u64) -> u64 {
    loop {
        let mut notified = std::pin::pin!(wake.notified());
        // Register before the check: a step landing between the two still wakes.
        notified.as_mut().enable();
        let (ready, pos) = {
            let st = stream.lock().unwrap_or_else(|e| e.into_inner());
            (st.seen >= global || st.closed, st.pos)
        };
        if ready {
            return pos;
        }
        notified.await;
    }
}

/// Binds the listen address, taking it from its holder only when told to.
///
/// # Invariant
///
/// A port somebody else holds is an error, named in full: who holds it, and the
/// two ways to be rid of it. A server that stops whatever is on its address by
/// itself ends servers nobody asked it to touch -- on 2026-11-10 a throwaway
/// server started on a copy of this home cancelled the one being used, and the
/// work of that night went with it. `--force` is the whole of the permission.
pub async fn bind_address(addr: SocketAddr, force: bool) -> anyhow::Result<UdpSocket> {
    let taken = match UdpSocket::bind(addr).await {
        Ok(socket) => return Ok(socket),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => e,
        Err(e) => return Err(e.into()),
    };
    let holder = udp_owner(addr);
    let who = match holder {
        Some(pid) => format!(" (pid {pid} holds it)"),
        None => String::new(),
    };
    if !force {
        return Err(anyhow::anyhow!(
            "{addr} is already in use{who}; nothing was stopped. Pass --force to stop it, \
             or ask it to stop with `cancel`"
        ));
    }
    let Some(pid) = holder else {
        return Err(anyhow::anyhow!(
            "{taken}; --force could not find which process holds {addr}"
        ));
    };
    // A recycled pid can name another program. `--force` takes the address from this program, never its current holder.
    let aim = match crate::tools::detached::aimed_own_program(pid) {
        Ok(Some(aim)) => aim,
        Ok(None) => {
            return Err(anyhow::anyhow!(
                "{addr} is held by pid {pid}, which is not this program; nothing was stopped"
            ));
        }
        Err(e) => {
            return Err(anyhow::anyhow!(
                "{addr} is held by pid {pid}, and what that process is could not be read: {e}"
            ));
        }
    };
    tracing::warn!(pid, %addr, "stopping what holds the address, as --force asks");
    if !crate::tools::detached::kill_tree(aim).await {
        return Err(anyhow::anyhow!(
            "{addr} is held by pid {pid}, and it did not stop"
        ));
    }
    // The port frees when the holder is really gone, not when the kill returns.
    for _ in 0..50 {
        if let Ok(socket) = UdpSocket::bind(addr).await {
            return Ok(socket);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(anyhow::anyhow!(
        "{addr} was held by pid {pid}; it was stopped, but the port did not free"
    ))
}

/// The pid listening on this UDP address, as the system's own table has it.
///
/// # Invariant
///
/// `netstat` rather than the API behind it: this runs once, at a startup about
/// to read a database, and the alternative is a page of unsafe code for one
/// number that is printed here anyway.
#[cfg(windows)]
fn udp_owner(addr: SocketAddr) -> Option<u32> {
    let out = std::process::Command::new("netstat")
        .args(["-ano", "-p", "UDP"])
        .output()
        .ok()?;
    let port = addr.port().to_string();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut cols = line.split_whitespace();
        if cols.next() != Some("UDP") {
            continue;
        }
        let local = cols.next()?;
        if local.rsplit(':').next() != Some(port.as_str()) {
            continue;
        }
        let _foreign = cols.next();
        if let Some(pid) = cols.next().and_then(|p| p.parse().ok()) {
            return Some(pid);
        }
    }
    None
}

#[cfg(not(windows))]
fn udp_owner(_addr: SocketAddr) -> Option<u32> {
    None
}

pub async fn serve(
    cfg: Arc<Config>,
    socket: Arc<UdpSocket>,
    d: Arc<Dispatch>,
    bus: EventBus,
) -> anyhow::Result<()> {
    let local = socket.local_addr()?;
    tracing::info!(%local, "gongga server listening (UDP)");

    let conns: Arc<Mutex<HashMap<SocketAddr, Peer>>> = Arc::new(Mutex::new(HashMap::new()));
    let next_id = AtomicU32::new(1);
    let mut buf = vec![0u8; 65507];

    loop {
        // `cancel` stops acceptance, not the socket; the tick is unconditional because a
        // `select!` guard is read once, on entry.
        let received = tokio::select! {
            _ = tokio::time::sleep(DRAIN_TICK) => {
                if d.shutdown.is_cancelled() {
                    break;
                }
                continue;
            }
            res = socket.recv_from(&mut buf) => res,
        };
        let (n, peer) = match received {
            Ok(v) => v,
            Err(e) => {
                // Windows says WSAECONNRESET when a peer's port has closed; not a
                // fault here, or every rude exit floods the log.
                if is_connreset(&e) {
                    tracing::trace!(error = %e, "ignored ICMP port-unreachable");
                } else {
                    tracing::warn!(error = %e, "recv_from failed");
                }
                continue;
            }
        };
        let frame = match Frame::decode(Bytes::copy_from_slice(&buf[..n])) {
            Ok(f) => f,
            Err(e) => {
                tracing::debug!(%peer, error = %e, "dropping malformed datagram");
                continue;
            }
        };

        // Clone the sender, drop the lock: a slow peer must not stall the loop.
        // A full inbox is ARQ's to retry.
        let known = conns
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&peer)
            .map(|p| p.tx.clone());
        if let Some(tx) = known {
            match tx.try_send(frame) {
                Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => {}
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    // Evict only if the address still maps to this sender, not a reconnect.
                    let mut map = conns.lock().unwrap_or_else(|e| e.into_inner());
                    let stale = map
                        .get(&peer)
                        .map(|p| p.tx.same_channel(&tx))
                        .unwrap_or(false);
                    if stale {
                        map.remove(&peer);
                    }
                }
            }
            continue;
        }

        // Unknown peer: only a SYN may open a connection.
        if !frame.flags.contains(Flags::SYN) {
            tracing::debug!(%peer, "ignoring non-SYN datagram from unknown peer");
            continue;
        }

        let (tx, rx) = mpsc::channel::<Frame>(FRAME_QUEUE);
        // The opening SYN is also this connection's first input: without it no
        // SYN-ACK goes out and the client redials.
        if tx.try_send(frame).is_err() {
            continue;
        }
        let conn_id = next_id.fetch_add(1, Ordering::Relaxed);
        conns
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(peer, Peer { tx, conn_id });
        let channel = protocol::accept(
            socket.clone(),
            peer,
            rx,
            Into::<protocol::ChannelConfig>::into(cfg.transport.clone()).tune_for_peer(peer),
            conn_id,
        );
        tracing::info!(%peer, conn_id, "client connected");

        let d = d.clone();
        let bus = bus.clone();
        let cfg = cfg.clone();
        let conns = conns.clone();
        tokio::spawn(async move {
            handle_connection(channel, d, bus, cfg, peer, conn_id).await;
            // Release the peer here: a client that merely vanishes is noticed
            // nowhere else. See `docs/notes/server-net.md`.
            let mut map = conns.lock().unwrap_or_else(|e| e.into_inner());
            let mine = map
                .get(&peer)
                .map(|p| p.conn_id == conn_id)
                .unwrap_or(false);
            if mine {
                map.remove(&peer);
                tracing::debug!(%peer, conn_id, "released peer entry");
            }
        });
    }

    // The loop left on the shutdown token, not after the last turn. See `docs/notes/server-net.md`.
    if d.shutdown.is_cancelled() {
        tracing::info!("server stopped");
    }
    Ok(())
}

pub(crate) fn server_info(cfg: &Config, d: &Dispatch) -> ServerInfo {
    ServerInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        build: protocol::BUILD.to_string(),
        pid: std::process::id(),
        started_at: crate::store::now_millis(),
        home: cfg.home.display().to_string(),
        cwd: std::env::current_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        model: cfg.model.model(),
        // Decided already: `--parent` at startup, or this handshake.
        owner: crate::signal::owner(),
        supervisor: crate::supervise::supervisor(),
        // From the first instant, not from when the socket is allowed to
        // close: the notice window is part of the drain.
        draining: d.shutting_down.load(Ordering::SeqCst) || d.shutdown.is_cancelled(),
        remotes: d.sessions.remote_names(),
    }
}

/// True for `WSAECONNRESET` (10054); see `docs/notes/server-net.md`.
fn is_connreset(e: &std::io::Error) -> bool {
    cfg!(windows) && e.raw_os_error() == Some(10054)
}

async fn handle_connection(
    channel: protocol::Channel,
    d: Arc<Dispatch>,
    bus: EventBus,
    cfg: Arc<Config>,
    peer: SocketAddr,
    conn_id: u32,
) {
    let (sink, mut stream) = channel.split();

    // Authenticate first: an unauthenticated peer must not see the catalog.
    let Some(client) = authenticate(&sink, &mut stream, &cfg.key, peer, conn_id).await else {
        return;
    };

    let mut bus_rx = bus.subscribe();
    // Deltas published before this subscribe never arrive; account for them up front.
    let seen_base = bus.position();
    // This connection's own stream: zero here, one step per event forwarded here.
    let conn_stream = Arc::new(Mutex::new(ConnStream {
        pos: 0,
        seen: seen_base,
        watched: HashSet::new(),
        closed: false,
    }));
    let wake = Arc::new(Notify::new());
    // Commands run elsewhere: one must not hold up the events owed here.
    // See `docs/notes/server-net.md`.
    let (commands, queued) = mpsc::unbounded_channel::<Queued>();
    tokio::spawn(run_commands(
        d.clone(),
        queued,
        sink.clone(),
        conn_stream.clone(),
        wake.clone(),
    ));
    if let Err(e) = send_server(
        &sink,
        &ServerMessage::Hello {
            protocol: protocol::PROTOCOL_VERSION,
            ship: crate::ship::link().protocol,
            server: server_info(&cfg, &d),
            // The one list: built-ins, client commands, and a script's.
            commands: d.offered_catalog().await,
            // One picture of a row, shared with the list and the per-step update.
            sessions: d
                .sessions
                .list()
                .unwrap_or_default()
                .iter()
                .map(|r| crate::commands::session_info(&d, r))
                .collect(),
            // The same list `--model` completes, and the one an edit republishes.
            models: crate::providers::model_table(),
            // The connection's own counter starts here; forwarded events step it.
            cursor: 0,
        },
    )
    .await
    {
        tracing::warn!(%peer, error = %e, "could not greet client");
        return;
    }
    // Not part of the greeting: a window attaching between two steps is told
    // every row, one event per provider.
    for reading in crate::quota::readings() {
        let _ = send_event(&sink, None, Event::Quota(reading)).await;
    }

    loop {
        tokio::select! {
            incoming = stream.recv() => {
                let Some(bytes) = incoming else { break };
                match decode_client(&bytes) {
                    Ok(ClientMessage::Hello { .. }) => {
                        tracing::info!(%peer, conn_id, label = %client.label, "client ready");
                    }
                    Ok(ClientMessage::Command { id, name, args, skill }) => {
                        let cmd = protocol::Cmd { name, args, skill };
                        // Cmd is this request's local echo, not a global event.
                        let echo = Event::Cmd {
                            id,
                            name: cmd.name.clone(),
                            args: cmd.args.clone(),
                            skill: cmd.skill.clone(),
                        };
                        if send_event(&sink, None, echo).await.is_err() {
                            break;
                        }
                        if commands
                            .send(Queued {
                                id,
                                cmd,
                                origin: origin_of(&client, peer),
                                arrived: std::time::Instant::now(),
                            })
                            .is_err()
                        {
                            // Nobody left to run it, so nobody left to answer.
                            break;
                        }
                    }
                    Ok(ClientMessage::Operation { id, operation }) => {
                        // An operation is answered where a command is: one
                        // handler, one behavior, whichever way it was asked for.
                        let Some((name, args)) = operation.as_command() else {
                            let result = Event::CmdResult {
                                id,
                                ok: false,
                                message: format!(
                                    "{operation:?} is the client's own state, not the server's"
                                ),
                                data: None,
                            };
                            if send_event(&sink, None, result).await.is_err() {
                                break;
                            }
                            continue;
                        };
                        let cmd = protocol::Cmd {
                            name: name.to_string(),
                            args,
                            skill: None,
                        };
                        let echo = Event::Cmd {
                            id,
                            name: cmd.name.clone(),
                            args: cmd.args.clone(),
                            skill: None,
                        };
                        if send_event(&sink, None, echo).await.is_err() {
                            break;
                        }
                        if commands
                            .send(Queued {
                                id,
                                cmd,
                                origin: origin_of(&client, peer),
                                arrived: std::time::Instant::now(),
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(ClientMessage::Watch { sessions }) => {
                        // The whole set replaces the last: a connection renders
                        // what it last said, and nothing before that.
                        let mut st = conn_stream.lock().unwrap_or_else(|e| e.into_inner());
                        st.watched = sessions.into_iter().collect();
                    }
                    Ok(ClientMessage::Bye) => break,
                    Err(e) => {
                        tracing::warn!(%peer, error = %e, "dropping unparsable message");
                    }
                }
            }
            delta = bus_rx.recv() => {
                match delta {
                    Ok(delta) => {
                        // A body reaches only a connection watching its session;
                        // state reaches every connection.
                        let pos = {
                            let mut st = conn_stream.lock().unwrap_or_else(|e| e.into_inner());
                            st.seen = st.seen.max(delta.index);
                            let pass = !delta.event.is_body()
                                || delta
                                    .event
                                    .session()
                                    .is_none_or(|name| st.watched.contains(name));
                            pass.then(|| {
                                st.pos += 1;
                                st.pos
                            })
                        };
                        wake.notify_waiters();
                        if let Some(pos) = pos
                            && send_event(&sink, Some(pos), delta.event).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        // A lost delta is a hole: burn one local number so the
                        // next event jumps and the client redials.
                        {
                            let mut st = conn_stream.lock().unwrap_or_else(|e| e.into_inner());
                            st.pos += 1;
                        }
                        wake.notify_waiters();
                        tracing::warn!(%peer, conn_id, skipped = n, "client fell behind");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }

    // A snapshot translation waiting on this stream must not outlive it.
    {
        let mut st = conn_stream.lock().unwrap_or_else(|e| e.into_inner());
        st.closed = true;
    }
    wake.notify_waiters();
    tracing::info!(%peer, conn_id, "client disconnected");
}

/// Who asked: the label the client gave, its peer, and the session it ran from.
///
/// # Invariant
///
/// Read once per command from the greeting's [`ClientInfo`], never guessed from a
/// command's arguments: a command names the session it acts on, and the origin is
/// the one it came from. See `docs/notes/server-commands.md`.
fn origin_of(client: &ClientInfo, peer: SocketAddr) -> Origin {
    Origin::Client {
        label: client.label.clone(),
        peer,
        session: client.session.clone(),
        parent: client.parent.clone(),
    }
}

/// Runs one connection's commands, one at a time and in the order they arrived.
/// See `docs/notes/server-net.md`.
async fn run_commands(
    d: Arc<Dispatch>,
    mut queued: mpsc::UnboundedReceiver<Queued>,
    sink: protocol::ChannelSink,
    conn_stream: Arc<Mutex<ConnStream>>,
    wake: Arc<Notify>,
) {
    while let Some(command) = queued.recv().await {
        // Two numbers: wait behind earlier commands on this connection, then the run.
        let ran_at = std::time::Instant::now();
        let outcome = dispatch(&d, &command.cmd, &command.origin).await;
        persist_command(&d, command.id, &command.cmd, &command.origin, &outcome);
        tracing::info!(
            command = %command.cmd.name,
            session = command.cmd.args.word("session").unwrap_or("-"),
            waited = ?ran_at.duration_since(command.arrived),
            took = ?ran_at.elapsed(),
            "command ran"
        );
        // A command's own events first: they are the answer, and the result that
        // follows is the sentence about it.
        let mut broken = false;
        for (index, event) in outcome.events {
            let sent = send_server(
                &sink,
                &ServerMessage::Row {
                    id: command.id,
                    index,
                    event,
                },
            )
            .await;
            if sent.is_err() {
                broken = true;
                break;
            }
        }
        if broken {
            break;
        }
        // A snapshot's `as_of` is global; restate it on this connection's numbering.
        let mut data = outcome.data;
        if let Some(global) = data
            .as_ref()
            .and_then(|data| data.get("as_of"))
            .and_then(|value| value.as_u64())
        {
            let local = local_as_of(&conn_stream, &wake, global).await;
            if let Some(object) = data.as_mut().and_then(|value| value.as_object_mut()) {
                object.insert("as_of".to_string(), serde_json::json!(local));
            }
        }
        let result = Event::CmdResult {
            id: command.id,
            ok: outcome.ok,
            message: outcome.message,
            data,
        };
        if let Err(e) = send_event(&sink, None, result).await {
            tracing::debug!(id = command.id, error = %e, "command reply connection closed");
            break;
        }
    }
}

/// Stores one harness-state command and its result as summary blocks.
///
/// # Invariant
///
/// Reads never enter the trajectory. A write is audit data for the reader, not a
/// provider item, so neither stored kind has a wire item. The command and result
/// share a call id, and each row is announced with the structured head it keeps.
pub(crate) fn persist_command(
    d: &Dispatch,
    command_id: u64,
    cmd: &protocol::Cmd,
    origin: &Origin,
    outcome: &Outcome,
) {
    if !writes_harness_state(&cmd.name) {
        return;
    }
    let Some(session) = trajectory_session(cmd, origin.session()) else {
        return;
    };
    let Some(row) = d.store.get_session(&session).ok().flatten() else {
        return;
    };
    let call_id = format!("{}{}", protocol::COMMAND_CALL_PREFIX, command_id);
    let head = protocol::Head::command(&cmd.name, &cmd.args);
    let command_index = match d.store.append_message(
        row.id,
        Kind::Command,
        &serde_json::json!({
            "text": head.summary(),
            "head": head,
            "call_id": call_id,
        }),
    ) {
        Ok(index) => index,
        Err(error) => {
            tracing::warn!(%session, command = %cmd.name, %error, "command was not stored");
            return;
        }
    };
    d.bus.publish(Event::ToolCall(protocol::ToolCallEvent {
        session: session.clone(),
        call_id: call_id.clone(),
        index: command_index,
        head,
        started_at: 0,
    }));
    d.bus.publish(Event::Transcript {
        session: session.to_string(),
        index: command_index,
        first: None,
    });

    let kind = if outcome.ok {
        protocol::HeadKind::Ok
    } else {
        protocol::HeadKind::Failed
    };
    let head = protocol::Head::new(kind, outcome.message.clone());
    match d.store.append_message(
        row.id,
        Kind::CommandResult,
        &serde_json::json!({
            "text": outcome.message,
            "head": head,
            "call_id": call_id,
            "ok": outcome.ok,
        }),
    ) {
        Ok(index) => {
            d.bus.publish(Event::ToolAnswer(ToolAnswerEvent {
                session: session.clone(),
                call_id,
                index,
                tool: String::new(),
                stream: ToolStream::Stdout,
                text: String::new(),
                done: true,
                head: Some(head),
                links: Vec::new(),
            }));
            d.bus.publish(Event::Transcript {
                session: session.to_string(),
                index,
                first: None,
            });
        }
        Err(error) => {
            tracing::warn!(%session, command = %cmd.name, %error, "result was not stored")
        }
    }
}

/// Waits for the client's `Hello` and checks its key; `None` means it closed.
async fn authenticate(
    sink: &protocol::ChannelSink,
    stream: &mut protocol::ChannelStream,
    expected: &str,
    peer: SocketAddr,
    conn_id: u32,
) -> Option<ClientInfo> {
    let greeting = tokio::time::timeout(HANDSHAKE_TIMEOUT, stream.recv()).await;
    let outcome = match greeting {
        Ok(Some(bytes)) => match decode_client(&bytes) {
            Ok(ClientMessage::Hello { client, key }) => {
                if key_matches(&key, expected) {
                    tracing::info!(
                        %peer,
                        conn_id,
                        label = %client.label,
                        build = %client.build,
                        parent = client.parent.as_deref().unwrap_or("-"),
                        "client connected"
                    );
                    return Some(client);
                }
                tracing::warn!(%peer, "rejected client: wrong key");
                "wrong key"
            }
            Ok(_) => "expected a Hello first",
            Err(_) => "unparsable handshake",
        },
        Ok(None) => return None,
        Err(_) => {
            tracing::debug!(%peer, "handshake timed out");
            return None;
        }
    };
    let _ = send_server(
        sink,
        &ServerMessage::Denied {
            reason: outcome.to_string(),
        },
    )
    .await;
    None
}

/// Length-independent comparison over every byte, so timing leaks no prefix.
pub(crate) fn key_matches(given: &str, expected: &str) -> bool {
    let a = given.as_bytes();
    let b = expected.as_bytes();
    let mut acc = a.len() ^ b.len();
    // No early exit, and a pad byte no hex key contains: both lengths are folded in.
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0xff);
        let y = b.get(i).copied().unwrap_or(0xff);
        acc |= (x ^ y) as usize;
    }
    acc == 0
}

async fn send_server(sink: &protocol::ChannelSink, msg: &ServerMessage) -> anyhow::Result<()> {
    let bytes = encode_server(msg)?;
    sink.send(bytes).await.map_err(|e| anyhow::anyhow!("{e}"))
}

/// Sends one event, reporting a reply too large to carry instead of dying.
///
/// # Invariant
///
/// A size refusal keeps the connection: the caller asked a question this channel
/// cannot answer, and the answer to that is a sentence, not a dropped link.
async fn send_event(
    sink: &protocol::ChannelSink,
    index: Option<u64>,
    event: Event,
) -> anyhow::Result<()> {
    let bytes = encode_server(&ServerMessage::Event {
        index,
        event: event.clone(),
    })?;
    let started = std::time::Instant::now();
    let outcome = queue_event(sink, event, bytes).await;
    // A send that waited is the one measurement of a client that is not reading.
    let waited = started.elapsed();
    if waited > SLOW_SEND {
        let peer = sink.peer();
        tracing::warn!(
            %peer,
            conn_id = sink.conn_id(),
            waited = ?waited,
            "client is not reading: its events are queued, and its next command is behind them"
        );
    }
    outcome
}

async fn queue_event(
    sink: &protocol::ChannelSink,
    event: Event,
    bytes: Vec<u8>,
) -> anyhow::Result<()> {
    match sink.send(bytes).await {
        Ok(()) => Ok(()),
        Err(ChannelError::MessageTooLarge { len, limit }) => {
            // Only a command result has a caller to tell; the rest has nowhere to go.
            let Event::CmdResult { id, .. } = event else {
                tracing::warn!(len, limit, "dropped an event too large to send");
                return Ok(());
            };
            let why = format!(
                "the reply was {len} bytes, over the {limit} bytes one message carries; \
                 ask for fewer rows with a range, e.g. `-500:`"
            );
            tracing::warn!(id, len, limit, "reply too large to send");
            let small = ServerMessage::Event {
                index: None,
                event: Event::CmdResult {
                    id,
                    ok: false,
                    message: why,
                    data: None,
                },
            };
            sink.send(encode_server(&small)?)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))
        }
        Err(e) => Err(anyhow::anyhow!("{e}")),
    }
}
