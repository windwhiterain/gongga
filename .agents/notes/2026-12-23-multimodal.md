# Multimodal attachments

Date: 2026-12-23  
Branch: `feature/multimodal`  
Base: `f461a07a0feb4f33026b93d3f6bbb3506acf213e`

## Decision

Replace the image-only attachment path with one media path for image, video and audio.
The public reference is `@multimodal(<path>)`; the skill is `multimodal.show`. There is
no `@image` alias. Stored rows use `attachments`, and every entry states its modality.
The physical `pictures` and `uploads` tables keep their names because their shape already
stores arbitrary bytes and MIME types.

Provider projection is face-specific:

- Responses: `input_image`, `input_audio` for WAV/MP3, explicit text for video.
- Chat Completions: `image_url`, `input_audio` for WAV/MP3, `video_url`.
- Anthropic Messages: `image`, explicit text for audio and video.

The roster's explicit modality list is enforced before copying. An omitted list remains
unstated and admits the attachment.

## Content and migration

`ship` protocol 40 replaces the required `image_refusal` prompt with
`modality_refusal`. `22-to-23.py` rewrites `messages.display` and
`pending_tasks.payload` from `images` to `attachments` and adds `modality`.
Published ship commit: `d64bfac9dc5cfd192cf4f79b34a11d7c9a88dc1e` (protocol 40,
including the concurrent harness-control metadata changes).

## Verification evidence

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0, 15 skills.
- `bash scripts/ship.sh --check`: exit 0, protocol 40 on both sides.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- `bash scripts/git_check.sh`: exit 0 after initializing source submodules.
- `bash scripts/handoff_selftest.sh`: exit 0.
- `bash scripts/upload_selftest.sh`: exit 0. It exercised real server and fake
  provider processes, saved image/audio/video rows, all three provider faces,
  capability refusal, upload reuse, expired-file recovery, and the migration.
- Skill smoke: exit 0 for PNG, WAV and MP4; output included
  `@multimodal(C:\resource\gongga\.worktrees\multimodal\.dev\multimodal-skill\clip.mp4)`.

## Not green

`bash scripts/remote_meta_selftest.sh` did not pass: the configured peer
(`lichen-vm`) timed out while creating the remote session. Its processes were
stopped by the test home's recorded server pid and confirmed command line. No
remote-reference claim is made from that run.

`bash scripts/meta_selftest.sh` was also attempted after modernizing its startup,
but its first-prompt assertion expects the retired single `system` row. The test
was restored to its committed shape except for the reference spelling; it is not
used as evidence here.

## Carried WIP

The main worktree's uncommitted `modalities: Option<Vec<String>>` changes were
carried into this branch with the user's approval. The main worktree was not
modified.
