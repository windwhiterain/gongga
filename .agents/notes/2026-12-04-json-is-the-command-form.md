# JSON is the command form

## What the user decided

A command is written as JSON -- `/name{...}` on a line, one object of fields -- and that
is the form a caller with no keys to press uses. The flag line stays as a second spelling
of the same thing, but nothing may be true of one and false of the other.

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
the window's own commands never got them in the JSON form. `Sticky::fill` is now called
there too; a value the caller stated still wins.

## Evidence

`scripts/client_input_selftest.sh`: PASS, 6 s, one offline client handed five lines, each
answer read off its frames -- refused with nothing sticky, filled once `set_sticky` wrote
`s1`, a stated field kept, and a stated session beating the sticky one.