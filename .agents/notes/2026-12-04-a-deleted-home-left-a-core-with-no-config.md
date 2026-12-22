# A deleted home left a core running with no configuration

2026-12-04, this machine. Asking the `proxy` skill to go global on Hong Kong found a core
that was still carrying the machine's traffic and could no longer be told anything.

## What was on disk

- `mihomo.exe` (pid 13536, started 2026-11-27 22:39) held 7890/7891/7897/9090 with
  `-f C:\Users\17124\.proxy\core\config.yaml`.
- `~/.proxy/core/` held only `mihomo.exe`, `out.log`, `err.log`, `cache.db`. The
  `config.yaml` its own command line names, `subscription.yaml`, `secret`, `core.pid`
  and `~/.proxy/mihomo.json` were all gone, as were `~/.proxy/config.json`,
  `~/.proxy/local.toml` and the `system-proxy-follow` watcher script.
- The controller answered `401 Unauthorized`, so the node list was in memory and out of
  reach: no mode, no selection, no reload, and a restart could not have read a file.
- The router at 127.0.0.1:7899 (pid 15120) still forwarded every host `via: mihomo`, so
  the machine's path was core -> 7897 with `dial DIRECT (match Match/)` in its log: the
  whitelist tail, not Hong Kong.

So "the proxy is running" and "the proxy can be configured" were two different facts, and
only the first one was true.

## What rebuilt it

1. The account API answers the key alone and returns the subscription:
   `GET https://api1f.qsvtm.com/portal/aiapi/subscribe` with `Authorization: Bearer flm_ak_…`
   gives `data.clash_url` (`https://api6.qsvtm.com/<path>/clash`). The discovery chain is
   `https://raw.githubusercontent.com/Faalemon/cloud/main/api.json` -> `api_url1`; the
   `/ep/s3c/api.json` hosts only name further API hosts, not the account path.
2. The subscription fetched that way carries 83 nodes including 9 Hong Kong ones.
3. The client's own render at `C:\SoftWare\FalemonVPN\bin\psox_config.json` is a *snapshot*
   (2026-11-20) whose trojan ports were all dead by 12-04 — a node list on disk is not a
   node list. Only the account API is worth trusting.
4. `mihomo` needs `geoip.metadb` beside its config for the vendor's `GEOIP,CN` rule, and
   the core's own download of it fails on a machine that needs the proxy to reach it. It
   was fetched once through the working core (`-x http://127.0.0.1:7897`) into
   `~/.proxy/core/geoip.metadb` (8,529,730 bytes).
5. `up()` re-rendered the config, `mihomo -t` passed, the core came up as pid 41844 on
   7897/9090 with 15 policy groups, and `global_to("香港")` measured the candidates
   (香港 I1 at 459 ms / 6655 KB/s) and wrote four places: `~/.proxy/mihomo-mode` = global,
   `config.yaml` `mode: global`, `local.toml` `prefer_country = "香港"`, and the running
   selection.

Evidence of the result: `curl -x 127.0.0.1:7897 https://api.ipify.org` and the same through
the router on 7899 both answer `143.246.51.46`, which `ipinfo.io` places in Hong Kong; the
core's own log says `[TCP] 127.0.0.1:54436 --> api.ipify.org:443 using GLOBAL`, and GLOBAL
reads back as `🇭🇰 香港 I1 | IEPL、豪华专享 | 3x`.

## Rules this turn earned

- **A home is deleted only after proving no core is running from it.** The pid file and the
  secret went with the config, so the running process could not even be stopped politely:
  the only remaining handle was its command line and the port it owned.
- **Prove the replacement before stopping the live path.** The subscription was rendered and
  its Hong Kong nodes probed on scratch ports (17897/15090) *while* the old core still
  served traffic; the switch was one verified step, not an experiment.
- **`~/.proxy/local.toml` is the machine's memory of the provider**: `[refresh] api`,
  `token_file` (a file holding `PROXY_TOKEN: …`), `mode_file` for the mode watcher. Without
  it `global_to` refuses, because nothing would keep the mode across a reload.
- No `system-proxy-follow` watcher is installed on this machine, so `mihomo-mode` is a
  declaration only; `config.yaml`'s `mode: global` is what survives a restart here.

## 2026-12-05: the same home was rebuilt from a dead snapshot

Another session recreated `~/.proxy` at 00:09 that day — `config.yaml` (10 KB), `config.json`
for the router, a new `mihomo.json` — but from the client's *11-20 snapshot*, whose trojan
ports were measured dead on 12-04, and it deleted `secret`, `core.pid`, `subscription.yaml`,
`local.toml` and `geoip.metadb` while the Dec-4 core (pid 41844) kept running in global mode.
So the running core and every file beside it disagreed, and its controller was unreachable
again (`401` on both the empty and the cached secret).

Turning global off therefore meant the same repair a second time: fresh subscription from the
account API, `geoip.metadb` fetched through jsdelivr (the skill's own download goes through
the environment proxy, which with the core down answers `502`), core restarted (pid 51588),
then `back_to_rules()`. After the restart the core's log has zero `using GLOBAL` lines and the
rule groups decide: `🐟 漏网之鱼[🇭🇰 香港 I5]`, `🎯 全球直连[DIRECT]`, `Ⓜ️ 微软服务[DIRECT]`.

Lessons added: `geoip.metadb` is part of the home, not a cache to delete — without it the
config's `GEOIP,CN` rule fails validation and the core will not start; and a config file on
disk says nothing about the process that is running beside it, so a rebuilt home must be
started, not assumed.
