# webui/main.rs

`gongga-webui` serves one phone page and the client child behind it: it binds the
address, mints the token, prints the addresses that work and then serves until the
listener fails or Ctrl-C.

## addresses()

The printed URL carries the token, because an address without it answers nothing. A
named bind prints that one address. `0.0.0.0` prints the loopback address and, when this
machine has a route to the outside world, the address a phone on the same network types.

## lan_ip()

The socket is connected, never sent to: `connect` on a UDP socket only picks the route,
so this asks the routing table for the address this machine would send from and puts no
datagram on the wire.

## Ctrl-C

`stop()` asks the attached window to leave and `idle()` waits for its child to end, so
the page's socket is closed with a reason instead of a reset.
