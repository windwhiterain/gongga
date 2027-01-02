# webui/server.rs

Serves the page and one WebSocket, both behind a token minted for this run.

## The token

Every request carries it: as `?t=<token>` on the address the host printed, and after the
first page answer as the `gongga=<token>` cookie it sets (`HttpOnly`; `SameSite=Strict`;
`Path=/`). Without it everything — the page, the assets, the upgrade — answers 403. The
page drives the harness, which is a shell behind a browser, so an address alone must not
be enough.

## same_origin()

A WebSocket upgrade is not subject to the same-origin policy, so it carries its own
check: the `Host` must name this port and be a loopback name or an **address literal**
(a DNS name is refused, which is what stops a rebound name from reaching this host), and
the `Origin`, when a browser sends one, must be `http://<that host>`. `authorized` runs
before this, so a stranger without the token never reaches the origin rule.

## State

`epoch` is the "which page owns the window" counter and `window` the mutex that
serializes windows (`docs/notes/webui-window.md`); `shutdown` and `attached` are what
let Ctrl-C wait for the attached window. `port` is the bound port, which is what the
`Host` check compares against.

## answer()

GET only. `/favicon.ico` answers 204 without a token (there is nothing behind it). `/`
answers the page and sets the cookie; the other assets come from `page::asset`; every
answer is `no-store`, because a rebuilt page must be the page served.
