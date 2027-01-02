# Channel interruption context

- Branch: `fix/channel-interrupt-context`
- Contract: when a channel wait is interrupted, the tool result must contain the same bytes already streamed to the UI.
- Change: `Channels::talk` records successfully published whole-line chunks and returns them on cancel/inbox, advancing the unread cursor past exactly those bytes. Stateless `exec` keeps the accumulated streamed output when cancelled.
- Timeout behavior is unchanged: it still answers empty and leaves the window for the watcher's notice.
- Verification: `cargo build` exit 0; directed real-process scenario passed (interrupted sqlite tool result contained `stream-one\nstream-two`); `channel_selftest.sh` exit 0 (`PASS · 62s · f4b516ee`); fmt/comments/test-layout/skill-contract all exit 0.
- Evidence: `.dev/verify/f4b516ee-channel-interrupt-context.json`.
- `channel_notice_selftest.sh` was attempted but its stale fake-session setup failed before sending a model request; it is not counted as a gate.
