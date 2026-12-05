# A command is JSON

## What the user decided

A command is one name and one JSON object -- `{name, args}`, the `Cmd` the wire carries.
A line is only a spelling of it: the flags a human types, or `{...}` after the name.
There is no second form of a command, so nothing may be true of one spelling and false
of another. (2026-12-04: "JSON 是 cmd 的唯一形式".)

## What was broken

`set_client_session{}` with no fields was refused with "name a session, or set a sticky
session first", with a sticky session set. Measured on a real offline client, whose home
held `[[sticky_cmd_arguments]] name = "session" value = "s1"`:

| line | answer |
| --- | --- |
| `/set_client_session` | `client s1 = false; render s1 = false` |
| `/set_client_session{}` | `name a session, or set a sticky session first` |
| `set_client_session{}` | the grammar reads a line with no `/` as prose, so this was a message to `s1` |

`submit_json` filled the sticky entries for a server command and not for a client one, so
the window's own commands could reach a handler with a value the caller left open.

## Where the fill lives

`Sticky::fill` is called once, in `window_command::run` -- where a command runs, not where
it was spelled. Both spellings therefore cannot disagree by construction; a value the
caller stated still wins. Nothing may fill a client command again at a line's parser.

## Evidence

`scripts/client_input_selftest.sh`: PASS, 6 s, one offline client handed five lines, each
answer read off its frames -- refused with nothing sticky, filled once `set_sticky` wrote
`s1`, the object spelling and the flag spelling both taking it, and a stated session
beating the sticky one.