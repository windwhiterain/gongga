# Session mention completion

The user asked for `@session(<Session>)` completion equivalent to `@file(<path>)`,
and chose literal insertion rather than inlining another session's history.

The shared `Reference` list owns the prefix so the parser and every front-end agree.
Session candidates reuse `session_paths`, preserving hierarchical navigation and the
closing `)` behavior. The server recognizes the reference but leaves it verbatim.
`SPEC.md` is unchanged because editing it requires separate user permission.
