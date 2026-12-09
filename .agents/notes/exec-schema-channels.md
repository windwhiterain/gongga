# Exec schema channel discovery

- Add `Argument.examples` and emit it in model-facing tool schemas.
- Expand every `exec` row's `bin.examples` from the configured channel table, including aliases.
- Append the configured names to the `bin` description and add the persistent-shell contract to the exec summary.
- No ship content or protocol change: the server enriches its own generated schema.
