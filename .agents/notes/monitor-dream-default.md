# Monitor-only dream default correction

- Ordinary `SessionConfig.dream` defaults to `false` again, including explicit SQL inserts so homes created by the mistaken build do not keep a default of true.
- `commands::create_session` is the monitor-only creation door and passes `dream = true` through the same `set_session` parser.
- Existing monitor rows are not rewritten; the default applies when the server creates them.
- Update SPEC, schema, docs, shipped self-control prose, and the existing monitor self-test to assert monitor on / ordinary off.
