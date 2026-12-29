# `crates/protocol/src/reference.rs`

One list of four spellings, in the crate both sides already share, and one reader
(`reference::written`, `reference::written_all`, `reference::split_machine`): the
server resolves a mention from it and the client draws one as a link from it.

The server parses `@multimodal(...)`, `@skill(...)`, `@file(...)` and `@session(...)`
in `crates/server/src/meta.rs`; the client completes them in
`crates/client/src/catalog.rs`. Two lists would let a completed reference be one the
parser does not read, and the failure would look like a completion that inserts
nothing.

What stays out of here is what each kind *means*: the parser resolves a picture,
the popup says "attach a picture". Neither belongs in a wire type.

## `meta_prefix`: the machine inside the group

`remote://` is the one spelling that names a machine, and it sits inside the reference's
own group: `@file(remote://p/notes.md)`. It lives here for the same reason the three
prefixes do -- the server parses it and the client completes it, so one spelling is what
keeps a machine a caller picked parseable, and a value with one group stays one value.

## `@multimodal` has two members, not one value

`@multimodal(<path>[, fps = <float>])` is read by `multimodal_args` inside `written`,
never by a second parser in the server or the client. `Written.value` is always the
path alone (unquoted, `remote://` prefix still in it for `split_machine`), and
`Written.fps` is `Some(f64)` only when `fps = ...` was stated. Because `value` is the
path alone, `document.rs` links the whole group to the file without stripping text.

Grammar: the first top-level member is the path (bare, or in `"..."`/`'...'`/backtick
quotes when it contains a `,`). After it only `fps = <float>` may appear, at most once.
One trailing comma before `)` is forgiven (the same keyboard comma `parse_object`
forgives); an empty middle member, an unknown key, a repeated `fps`, or an `fps` that is
not finite and `> 0` refuses the whole group (`written` returns `None`), so a malformed
call is prose rather than half-read. `unquote` and `group` are public so the client's
completion reads quotes and group bounds by the exact same two functions.
