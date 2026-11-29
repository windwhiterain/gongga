# 2026-11-29 peer `whiting_main`: a route out, gh, and Rusd's new home

`whiting_main` is `whting@192.168.1.3` (Ubuntu 24.04.5, `/home/whting`, 327 GB free). It had no
proxy at all: `api.ipify.org` refused, `archive.ubuntu.com` hung, `cli.github.com` measured
4.7 KB/s, and `apt-get install gh` took 8m49s that way. Every network call a gongga channel makes
there pays that until something changes.

## The route out is a mihomo unit on the peer, not this machine's core

- `~/.proxy/core/mihomo` — mihomo v1.19.34, linux-amd64. Fetched here through the local proxy and
  copied over LAN: the peer cannot fetch its own copy, because that download *is* the thing it lacks.
- `~/.proxy/core/config.yaml` — a copy of this machine's rendered `~/.proxy/core/config.yaml`
  (proxies, groups, rules). That file has no `tun:` and no `dns:` section, which is what makes it
  portable; a config with either would need rewriting, not copying.
- `/etc/systemd/system/mihomo.service`: `User=whting`, `ExecStart=…/mihomo -d /home/whting/.proxy/core`,
  `Restart=on-failure`, enabled. It belongs to no session, so a channel ending cannot take it down.
- Mixed port 7897, controller `127.0.0.1:9090`, the same secret as this machine's core.

**The default selection was not a node.** `🚀 节点选择` begins with
`消息: 10条未读，在APP查看` — a vendor notice that accepts the connection and fails it. Every
request through the fresh core failed until a real node was selected;
`~/.proxy/core/bench.sh` on the peer now does that choice: latency shortlist over all 81
candidates (all answered, 403–683 ms), then a real 8 s download per candidate through the proxy.

| node | measured |
| --- | --- |
| 🇸🇬 新加坡 I3 | 12.8 MB/s (chosen) |
| 🇯🇵 日本 I2 | 8.1 MB/s |
| 🇭🇰 香港 I1 | 259 KB/s |
| 🇯🇵 日本 I3 | 150 KB/s |
| 🇨🇳 台湾 I0 | 40 KB/s |

Latency ordered the shortlist and predicted nothing: 香港 I3 was second-fastest by delay and
150 KB/s by download. The choice lives in `~/.proxy/core/cache.db`; `systemctl restart mihomo`
keeps it (checked — `now` unchanged after restart). A wiped `cache.db` returns to the notice.

## Rules: three added, one dropped

The copied list already sends `github.com` → 漏网之鱼, which covers `cli.github.com` as well, so
that rule was dropped again once `…/rules` showed it never hit (index 23, `hit 0`). What is left
before `MATCH,DIRECT` is what the old list lacked and this host needs: `crates.io`,
`files.pythonhosted.org`, `static.rust-lang.org`. `crates.io` recorded 3 hits during the first
`cargo fetch`. The list's own `crate.io` (index 4) and `index.crate.io` (index 12) are typos in
this machine's local rules; left alone there.

## Where the peer's shells read it

- `/etc/profile.d/99-gongga-proxy.sh` — `HTTP(S)_PROXY`/`http(s)_proxy` plus a `NO_PROXY` covering
  loopback, `192.168.0.0/16`, `10.0.0.0/8`, `172.16.0.0/12`, `.local`; escape hatch
  `NO_GONGGA_PROXY=1`.
- `/etc/profile.d/99-gongga-rust.sh` — `~/.cargo/bin` on `PATH`; rustup's own edit never reached a
  login shell on that host, so `cargo` was `command not found` in a channel.
- `/etc/apt/apt.conf.d/99proxy` — `Acquire::{http,https}::Proxy`.
- `~/.bashrc` has the same exports for interactive shells, but **it returns early for
  non-interactive shells**, so `bash -lc` — what a channel runs — never saw them: the first probe
  read `HTTPS_PROXY=none`. The `profile.d` files, not `.bashrc`, are the contract.

## Two traps on that host

1. **`~/.local/bin/bash` and `~/.local/bin/python3` are container-probe shims**
   (`proot -r …/gongga-container-probe/rootfs-py36`) and they are broken: `proot` dies with
   `libtalloc.so.2: version 'GLIBC_2.38' not found`. They shadow `bash` and `python3` for anything
   that resolves through `PATH`, which is why a script here must say `/bin/bash`, `/usr/bin/python3`
   (3.12), `/usr/bin/curl`. They are another session's work and were left in place.
2. `curl` without `-L` reports `bps=0` on GitHub release URLs (302 → `objects.githubusercontent.com`),
   which looks exactly like a dead proxy. Every throughput number above used `-sSL`.

## gh

`gh 2.106.0` from the official apt repo (keyring in `/etc/apt/keyrings`, list in
`/etc/apt/sources.list.d/github-cli.list`). Logged in as `windwhiterain` by piping this machine's
`gh auth token` over ssh into `gh auth login --with-token`, so the token was never printed;
`gh auth setup-git` wrote the credential helper (protocol https). `gh api user -q .login` answers
through the proxy.

## Rusd

`git clone https://github.com/windwhiterain/Rusd.git ~/Rusd` — 12 MB in 2.9 s, `main @ ed5819d`.
`cargo fetch --locked` 17 s; `cargo test -p rusd-core` ok (that crate holds no tests); rust 1.100.
Rusd's `AGENTS.md` still describes `lichen-vm` / Windows / MSVC (`source scripts/msvc-env.sh`),
none of which exists on this peer — it is stale for anything done here.

## Verifying it again

```bash
/bin/bash -lc 'echo $HTTPS_PROXY'                       # http://127.0.0.1:7897
/bin/bash -lc '/usr/bin/curl -sS https://api.ipify.org' # an exit IP, not a refusal
systemctl is-active mihomo
/bin/bash ~/.proxy/core/bench.sh                        # re-pick the fastest node
```
