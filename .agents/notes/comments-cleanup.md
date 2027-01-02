# Comments policy cleanup

Base: `94eca428e75cc758ecb4362e574ee440f3cbd707`.

- Reduced 141 comments violations across 36 Rust files to zero without changing code.
- Preserved invariant and safety meaning; removed headings from inline comments.
- `comments-check`, `cargo fmt --check`, `cargo build`, `test-layout-check`, and `skill_contract.sh` pass.
- `ship.sh --check` remains red because the unchanged `ship` gitlink `66918f4` speaks protocol 26 while this build reads 27. Main has the same gitlink.
- Evidence: `.dev/verify/94eca42821183-comments.json` (gitignored).
