# protocol/channel.rs

## channel

UDP gives us no ordering, no delivery guarantee and no fragmentation, so this
module adds exactly those three things and nothing else: no encryption, no
congestion-control research project, no stream abstraction. The unit of
retransmission is the *packet*; the unit of delivery to the caller is the
*message*, reassembled and emitted in the order it was sent.

Recovery strategy:

* cumulative ACKs, piggybacked on outgoing data whenever possible,
* per-packet retransmission timers with RFC 6298 RTO and exponential backoff,
* fast retransmit of the oldest in-flight packet on the third duplicate ACK,
* a fixed send window intersected with the peer's advertised receive window,
* a bare ACK every `keepalive` interval, so cross-machine NAT mappings do not
  silently expire.

Packets are delivered to the reassembly layer strictly in sequence order
(out-of-order packets are buffered, not delivered), so a message's fragments
always arrive contiguously and reassembly is a simple append.

## ChannelConfig

The defaults are sized for a LAN/Internet link between a single CLI and a single
server, where round trips are a few milliseconds and messages are at most a few
hundred kilobytes.

Every field of `ChannelConfig` is public and the struct is what each front end
builds with `..ChannelConfig::default()`, so a caller can hand over bounds that
the arithmetic was written to assume are sane. `ChannelCore::new` settles the two
it cannot check: `clamp` panics when `min_rto > max_rto`, so the pair is taken in
whichever order it arrived, and `tokio::time::interval` asserts a non-zero
period, so a zero `tick` becomes the default one. Settled at construction rather
than at each use, because the task that would notice is the channel's own I/O
task -- it has no caller to report to. Backing off multiplies the RTO, so
`effective_rto` and `packet_rto` saturate for the same reason.

## ChannelConfig::tune_for_peer

A channel's timers and frame size are local choices. The frame header names a
message's fragments, not the sender's MTU, and an ACK's timing belongs to the
receiver, so each end tunes itself from the peer address and nothing is
negotiated. `link`, `bridge` and `server/net` all call it at construction.

A loopback peer gets what that link can actually use:

| field | default | loopback |
| --- | --- | --- |
| `ack_delay` | 20 ms | 0 |
| `tick` | 10 ms | 1 ms |
| `initial_rto` | 200 ms | 20 ms |
| `min_rto` | 50 ms | 5 ms |
| `keepalive` | 2 s | 10 s |
| `mtu` | 1200 | 8192 |

`ack_delay` is the largest transport-side latency here: a one-way event stream
has no outgoing data to piggyback an ACK on, so the default waits a full 20 ms
before answering a packet that crossed loopback in under 1 ms. The longer
keepalive cuts idle traffic by five times. A cross-machine peer keeps every
default, including the 1200-byte MTU that avoids IP fragmentation.

Only a field still equal to its default is changed, so an explicit
`[transport]` value on the server wins: `mtu = 1400` stays 1400 even on
loopback. The client has no such override yet. A loopback address that is really
an SSH tunnel is therefore the known blind spot -- the client would send 8192
-byte datagrams through a path that fragments them; point it at a non-loopback
address in that setup.

## tune_socket_buffers

`connect` and `accept` size the OS UDP receive and send buffers to at least four
in-flight windows (`window * mtu`, minimum 256 KiB). Windows' default 64 KiB receive
buffer holds only about nine 8 KiB loopback datagrams; without sizing it, a full
64-packet window burst loses most of its datagrams in the kernel before the channel
task can read them, turning loopback bursts into RTO and head-of-line stalls. Each
channel loop pass also drains everything already queued in `inbox` and `out_rx`
with `try_recv` before flushing once, instead of paying a `select!` pass per frame.

## Inbound

Two things must not live in the I/O task: how far behind the caller is, and the
reader task that feeds the socket.

## Inbound::pending

This is what the peer is told the receive window is. A consumer that stops
reading therefore slows the sender down instead of filling memory, and --
because nothing here is ever awaited by the I/O task -- without stopping it from
answering ACKs or retransmitting.

## ReaderAbort

The reader spends its life blocked in `recv_from`, and nothing wakes it when its
connection is replaced: the peer stops sending, so its only exit -- a failed
`send` on a closed queue -- never happens. A client that reconnects would leave
one task and one `Arc<UdpSocket>` behind per attempt, which is exactly what a
TUI redialing a restarted server does.

## Channel

The channel owns its socket-side task. When that task exits, `send` fails and
`recv` yields `None`, so callers do not need a separate liveness check.

Dropping every handle (both halves, after `Channel::split`) also stops the reader
task, so a replaced connection leaves nothing running.

## Channel::split

Both halves can be driven concurrently by a `select!` loop, and dropping either
ends the channel. The reader task lives until the last half is dropped, so a half
that is still in use keeps the socket open.

## ChannelSink::_shared

A sink with nobody receiving beside it is still a link somebody may come back to.

## is_refusal

A datagram sent to a port nobody is listening on comes back as an ICMP
unreachable, and the OS reports it as an error on the *next read of the socket
that sent it*: `WSAECONNRESET` on Windows, `ECONNREFUSED` elsewhere. Nothing about
this socket is wrong, and the address has just answered a question nobody asked
in words -- so it is recorded rather than swallowed, and the read stops as it
would on any other error.

The distinction matters on a cold start: a window that dials a home whose server
has not come up yet is not looking at a broken link, it is looking at an empty
port, and the answer to that is to start a server rather than to report a fault.

## ChannelStream::refused

Why a channel ended, asked after `recv` has said `None`: the socket is the only
party that saw the refusal, and the caller is the only party that can decide what
to say about it. A server channel never sets it -- the demultiplexer owns that
read, and it treats a refusal as noise (`server-net.md`).

## ChannelCore::packet_rto

Backing off per packet rather than per channel is what keeps a burst of losses
from stalling every other in-flight packet: one unlucky fragment does not push
the whole window's timers out.

The `min_rto`/`max_rto` clamps here and in `effective_rto` are not the ladders of
`docs/notes/protocol-retry.md` and are not meant to follow them: this is one packet's
timer inside a bounded retransmit loop, and its bound is what lets a lost packet become
`ChannelError::Timeout` rather than an ever-longer wait. Growing it without a ceiling
would turn "the peer is gone" into "wait forever", which is the opposite of what that
loop is for.

## Sender

The sending half is immutable and shared with the timer path; the receiving half
is a per-peer inbox that a demultiplexer fills. That split lets a server serve
many connections from one bound port, and keeps `select!` from having to hold a
mutable borrow across branches.

## accept

`inbox` is fed by the server's demultiplexer, which owns the listening socket.

## spawn_inner

Delivery to the caller never goes through a queue that can block: the task below
also drives ACKs and retransmission, and waiting on a slow consumer there stops
both -- the link looks hung while both ends are alive. Ordering and reliability
are preserved instead by *advertising* a smaller receive window as the backlog
grows, so the peer stops sending rather than our memory or our timer loop
growing.

## spawn_inner (advertised window)

What the peer is told about our receive buffer, recomputed every pass: it is
`cfg.window` minus the messages the caller has not taken yet, so a consumer that
stops reading makes the sender slow down instead of stalling ACKs and
retransmits here.

## on_frame

`RST` is an abort: the channel ends with `Reset`. `FIN` is a close: the peer has
finished, so the reader stops at once with `Closed` and the socket is released,
rather than retrying against a connection that is already gone. Both are sticky:
the state moves to `Closing` and nothing is sent after it.

There is no half-close. `FIN` is emitted only when the sender's own reader has
already finished, so its socket is about to go and nothing can still arrive from
that side; the receiver ends both directions rather than waiting to see whether
the sender had more to say. A peer that wanted TCP's "I am done writing, keep
sending to me" would need a different frame, and no such peer exists here.

## on_tick (retransmit)

Retransmit every in-flight packet whose own timer has expired, a handful per
tick. Doing one at a time would turn a burst of losses into a multi-second stall
on a link with any real latency.
