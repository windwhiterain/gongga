# `ship/skills/gongga/gongga.py`

`gongga.py` is the Python client for the server's command layer. It lives in the
content repository and is installed at
`<home>/ship/skills/gongga/gongga.py`; the agent-facing manual is the
`gongga` skill, while this note records the wire and lifetime rules the module
implements.

## Role

The harness answers commands by name. The Python client puts those names on a
connected object so a script can say what it means instead of constructing a
command line and parsing JSON from stdout:

```python
import gongga

with gongga.connect() as server:
    server.set_session(id="main", cwd="/tmp")
    server.send_message(session="main", message="go")
    reply = server.call("get_trajectory", session="main", range="-5:")
```

The module keeps no command list. The HTTP greeting carries the catalog, and a
connected client exposes every published name through `__getattr__`. A skill
function is the same call with `skill` set; when the catalog row already carries
its skill, the method form needs no extra field.

## Wire

The client uses the server's HTTP door:

- `GET /hello` authenticates with `Authorization: Bearer <key>` and returns the
  greeting. `commands` is the catalog, `server` is server metadata, and `http`
  describes the door that answered.
- `POST /cmd` sends one `Cmd` object:
  `{"name": "<command>", "args": {...}, "skill": null|"<skill>"}`.
- Every request carries `X-Gongga-Session` and `X-Gongga-Label`. The session is
  the caller's sticky identity unless the client was constructed with another
  one; the label defaults to `<machine>/<pid>`.

A command answer is one JSON object. `ok` and `message` say whether it ran and
what the server said; `data` is its structured answer, and `rows` is exposed as
`Reply.events`. A command answer has no stream position: it belongs to this HTTP
request, not to the server's delta stream.

## Connection and caller

`gongga.connect()` reads `GONGGA_HTTP` for a `host:port` endpoint. It takes the
key from `GONGGA_KEY` when set, otherwise from `<home>/server.key`, where
`GONGGA_HOME` defaults to `~/.gongga`. `Client` takes its session from
`GONGGA_SESSION` unless `session=` names one.

A `Client` is stateful: it owns the greeting, catalog and HTTP connection. Use
it as a context manager or call `close()`. A transport failure closes the
connection and raises `Unreachable`; the next explicit `connect()` starts a new
greeting.

## `call` and catalog methods

`server.call(command, /, skill=None, **arguments)` returns a `Reply` whether the
server ran or refused the command. The command name is positional-only so a
command argument named `name` cannot shadow it.

`server.<command>(**arguments)` is the raising form. It resolves the name from
the greeting's catalog and calls `raise_for_status()`, so a refusal becomes
`GonggaError` carrying the server's own sentence and the original `Reply`.

Arguments travel as their JSON values. An object stays an object, a list stays
a list, `None` becomes `null`, and omitting an argument leaves the server's
default in force. The client does not coerce values to their annotations.

## Errors and answers

| name | meaning |
|---|---|
| `Reply.ok` / `.message` / `.data` / `.events` | ran or refused, the server's words, its structured answer, and rows seen with the answer |
| `Reply.raise_for_status()` | returns the successful `Reply`, or raises `GonggaError` |
| `GonggaError` | the server answered and refused, or returned a malformed answer |
| `Unreachable` | no usable HTTP answer arrived; this is not a command refusal |

`Reply.__bool__` is `Reply.ok`, so `if server.call(...):` tests success. Code
that needs the refusal's data should inspect `reply.ok` explicitly instead.

## Skill boundary

`gongga.py` is a library, not a model-callable skill function. `connect()`
returns a stateful `Client` and `call()` returns a `Reply`; neither is a JSON
tool answer. Skill packages and the PTC kernel import the module directly. The
public `gongga` skill documents that use, and the same directory is the
shared runtime. Its package `__init__.py` delegates the client attributes to
`gongga.py` through `__getattr__`, so `import gongga` works whether the runtime
directory or the skills root is on `sys.path`; skill discovery still sees only
`ask`.

A script should not spawn `gongga-cli` and parse its printed lines when it can
use this client. The command line is the human-facing shape; `Reply` already
separates success, refusal, structured data and events.
