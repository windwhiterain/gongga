# Clone session cache key

Status: implemented, rebased onto latest main, and verified; ready to squash and
merge.

- `sessions.session_key` is the persistent provider-affinity key.
- New sessions receive `gongga-<128 random bits>`; version 12 backfills existing
  rows with their previous wire value, `gongga-<row id>`.
- `clone_session` copies `session_key` unchanged while keeping a distinct row id.
- `RequestSource` carries the stored key to `prompt_cache_key` and session-id
  headers; transcript lookup still uses the row id.
- The content repository had already published protocol 20 and `10-to-11.py` for
  transcript authorship. This change completes the matching harness protocol
  switch and publishes `11-to-12.py` as content commit `dc4618a`.

Verification:

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `11-to-12.py` on a temporary SQLite database: exit 0; second run is a no-op
  and non-empty keys are preserved.
- Real server on the rebased build: `source` and `clone` have equal
  `session_key`, `independent` differs, and source/clone row ids differ.
- `comments-check`: exit 1 with the same 70 baseline violation groups as the
  local main base; no new group.
- `test-layout-check`: exit 0, 0 violations.
- `scripts/skill_contract.sh`: exit 0, 11 skills.
- `scripts/ship.sh --check`: exit 0, protocol 20 agrees and `dc4618a` is published.
