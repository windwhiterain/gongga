# Session `dream` configuration

- Rename the public `SessionConfig.keep_alive` field and published session field to `dream`.
- Default new ordinary and monitor sessions to `dream = true`; a dream clone remains explicitly off.
- Keep `cancel --keep_alive` unchanged: it detaches channels and is not the session setting.
- Keep the existing SQLite column names to avoid a storage-only migration.
- Update shipped self-control prose; bump ship protocol because the public configuration shape changes.
- Verification: affected Rust build, formatting, comments/layout checks, skill contract, ship check, and the existing dream/self-control/prompt shell self-tests.
