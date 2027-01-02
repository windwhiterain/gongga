# Tool waits bounded by the model cache window

Session: `wait`. Worktree: `.worktrees/tool-wait-cache-wait`.

- The active model tier's stated cache window is carried in `ToolContext::wait_limit`.
- `exec.wait` and `wait.time`, including their defaults, are silently shortened to that window.
- A model with no stated cache window keeps the existing wait behavior.
- This is the tier's whole stated window, not its heartbeat margin or an estimate of remaining lifetime.
- Verification: `cargo build` exit 0; real-process tier-only scenarios passed (`wait=1.010s`, `exec=1.028s`, uncached `1.208s`). Evidence: `.dev/verify/21213215-tool-wait-cache-window.json`.
- No Rust tests added.
