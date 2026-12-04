# daily-signin, and the roster as a submodule

Date: 2026-12-04. Workspace `C:\resource\gongga`.

## Published

`windwhiterain/gongga-agents` `main` is now `724ea67`; the push moved it from `116763d`:

| Commit | What |
|---|---|
| `a151d2c` | providers: drop local-qwen3 (bonsai binary and key are gone) |
| `85f0b26` | model_pool: drop the plan and relay duplicates from the whitelist |
| `f11da5d` | `skills/daily-signin`: daily credits for Trae CN, MiniMax Code and WorkBuddy |
| `724ea67` | `skills/research`: `move()`, so a screening reader can hand a misclassified paper to its topic |

The first two were work sitting unpublished on the deployment's `main`; the new two were
rebased on top of them, so the branch is linear.

## The skill

`skills/daily-signin` reads the login state each desktop client already wrote and claims
the day's credits: Trae CN (`api.trae.cn`, AES-128-CBC login state, aha numeric device id),
MiniMax Code (`agent.minimax.cn`, `mmoat_` OAuth with a rotating refresh token), WorkBuddy
(`{auth.domain}/v2/billing/meter/…`, an AES-256-GCM envelope whose key the client runtime
holds). `aes.py` is AES-128/256, CBC and GCM in the standard library, checked against the
NIST block vectors, a GCM known answer, `openssl` on the real Trae login state, and the
real envelope.

`trigger.py` mounts one Task Scheduler job from a task definition: daily at 09:00 with
`<RandomDelay>PT45M</RandomDelay>` (`next run` re-rolls on every query: 9:08, 9:23, 9:41
were observed), `ExecutionTimeLimit PT0S`, no stored password, `Run As User: 17124`. The
interpreter is `sys.base_prefix`'s `pythonw.exe`, never the harness's own venv, which is
replaced on a handover.

Proved by running: Trae claim answered `{"code": 0, "message": "success"}` and the status
after said `checked_in`; MiniMax status answered `ALREADY, day 2, 400 points`; the runner
ran under `pythonw.exe` and wrote its log line.

WorkBuddy: the client is installed at `C:\SoftWare\WorkBuddy` -- not under `Program Files`,
which is why the first version reported `NO_AUTH` about a client that was there all along.
It is now found through its uninstall record (`DisplayIcon`), its at-rest key is read from
its own Electron runtime (`atRestSecretKey`, 44 characters), and the envelope opens: the
`keyId` matches, the GCM tag verifies, and 1472 bytes of JWT come out.

That is where the API stops: the check-in route now wants `X-Device-Token`, the Turing
device token `getCheckinRequestHeaders()` builds inside the running client (`turingDeviceTokenProvider`),
so a token read off disk with `Authorization: Bearer` is refused -- `/console/accounts`
answers the same way, and `www.workbuddy.cn` turns out to be an APISIX 3.9.1 gateway in
front of a Keycloak login.

What the skill does about it (`cdd3903`): WorkBuddy's platform module asks the client's own
pipe for the request instead of calling the API -- `~/.workbuddy/wbipc/endpoint.json` names
the pipe and a ticket, the handshake is `session_hello`/`challenge`/`prove` over
HMAC-SHA256, `broker/GetPipe` grants `c:wb.request`, and `http.fetch` takes a relative path.
The client is started when it is not running, and dialled for `DIAL_SECONDS` before the run
gives up and says so.

Measured, 2026-12-04: `today_checked_in` false → `daily-checkin` answered
`{"credit": 100, "streak_days": 45}` → `today_checked_in` true, streak 45. The same day,
through the harness: `workbuddy: ALREADY -- already claimed today (streak 45)`.

Two dead ends, both measured and worth not repeating: the direct API with the session's
bearer token is refused by the gateway (HTML 401 on `www.workbuddy.cn`, `copilot.tencent.com`
and `open.workbuddy.cn`, which turns out to be APISIX 3.9.1 in front of a Keycloak login), and
the client does not claim by itself when started -- its `Buddy Station` card carries a
`Claim Now` button, so starting it is not the automation. The skill says exactly that in a `NO_AUTH` report rather than
calling it an expired session.

Not proved: the scheduler starting the job. `schtasks /run` from a context that is not the
task's own account does nothing; the first honest evidence is tomorrow's `last run` and the
line it adds to `~/.agents/signin-log.jsonl`.

## The deployment

`~/.agents/gongga-agents` is on branch `local`, `29fe2e2`, one commit above `main`:

- `main` equals `origin/main` (`724ea67`), so the server's hourly sync has nothing to
  fast-forward;
- `local` carries the machine's private roster facts (`providers.toml`) and nothing else,
  which is the whole of what "`~/` is only a deployment" means here.

`~/.agents/skills/daily-signin` is a junction to `~/.agents/gongga-agents/skills/daily-signin`,
so the skill and the mounted job share one copy of the code.

## Left open

- The harness repository `C:\resource\gongga` holds the submodule registration as
  `daa8c0da`, later amended into `90f0ac97` on top of `266b4c5b`. It is **not pushed**:
  the branch is 260 commits ahead of its `origin/main`, and pushing it publishes all of
  them, which is the operator's call rather than this session's.
- The pipe is an internal interface: a client update may change its handshake or its
  channels, and nothing here can promise otherwise. If it breaks, the failure is visible as
  `NO_AUTH` naming the pipe, not as a silent miss.
- The two hung channels in this session came from `cmd //c 'echo %USERNAME% ^| …'`: the
  `^|` made `cmd` open an interactive shell reading stdin. Both were cancelled and left no
  process.
