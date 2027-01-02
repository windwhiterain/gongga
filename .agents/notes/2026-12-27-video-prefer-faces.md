# Video on both providers' prefer faces (2026-12-27)

## Goal

Roster `gongga-agents/providers.toml` fixes the prefer faces (not to be changed to suit
harness limits):

- `kimi-coding` → `openai-completions`
- `minimax-cn` and `minimax-cn-plan` → `anthropic-messages`

## Decisions and constraints from superior

- Do not edit prefer in roster, and do not touch the user's uncommitted edits in the
  source `gongga-agents/providers.toml` working tree.
- Kimi Chat Completions `video_url.url` must be `ms://<file-id>` after Files API upload
  with `purpose="video"` (Kimi rejects public URLs there); omit `expires_after` and use
  request-local copy dedup + `uploads` table reuse like `image_part`/`mint`.
- MiniMax Anthropic Messages supports `type="video"`, but `Face::Anthropic` is shared by
  stock Anthropic (no video block) and other compatible providers: emit `type="video"`
  only under provider/route gating. Model-level admission stays the roster's
  `modalities` gate (`Capabilities` refuses video before copying otherwise).
- Unreadable copy / refused upload on Kimi and MiniMax becomes an explicit `text` notice
  naming the file, not a cross-shape fallback.

## Design

- `Uploader` carries `UploadDialect` (`Generic`, `Kimi`, `MiniMax`) computed once from
  route id and `base_url` host suffixes. No roster schema or capability-bit change is
  needed, so live homes do not wait on a community-catalog publish and older builds are
  unaffected.
- `Uploader::upload` takes `UploadKind` (`Image` keeps `user_data` + `expires_after`;
  `Video` uses `purpose="video"` on `{base}/files` for Kimi, and
  `purpose="video_understanding"` on `{origin}/v1/files/upload` for MiniMax — stripping a
  trailing `/anthropic` from `base_url` first). MiniMax `file.file_id` is read as string
  or integer without `f64`; `base_resp.status_code != 0` is an error.
- `Files` memoises video ids in `video_resolved` (`Arc<Mutex<HashMap>>`, shared across
  clones, never locked across `.await`) and shares `mint`/`upload` quota-reclaim logic
  with images.
- MiniMax `type="video"` uses `source: {"type":"url", "url":"mm_file://<id>", "detail":"default"}`;
  `anthropic::block` accepts `image` and `video` parts with object `source`.

## Verification (2026-12-27, commit `9f65c109`)

- Fake-server process E2E: Kimi 1 upload (`purpose="video"`, no `expires_after`), all
  URLs `ms://kimi-file-1`, reused across turns; MiniMax `/anthropic` stripped before
  `/v1/files/upload`, `purpose="video_understanding"`, exact 64-bit integer `file_id`
  `123456789012345680` in `mm_file://`, `type="video"` passed `anthropic::block`.
  Non-video model got no attachment/upload; stock Anthropic got text notice; generic
  Chat kept inline data URL; `uploads` rows persisted.
- Live Kimi `k3.1-pro` (`openai-completions`): 2 turns `Done`, both answered
  `red, green, blue`, `file_id` reused across turns.
- Live MiniMax M Plan `minimax-cn-plan` (`MiniMax-M3.1-Flash`, `anthropic-messages`):
  2 turns `Done` (22.38s / 0.708s), both answered `red, green, blue`, `file_id`
  `478435391488566` reused. PAYG `minimax-cn` key failed HTTP 402 insufficient balance
  (account balance, not wire shape; upload + `file_id` reuse worked there too).
- Gates passed: `cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `submodule_clean_check.sh`, `git_check.sh`, `ship.sh --check --local`,
  `upload_selftest.sh`.
