# Live evolve after native catalog cache fix (2027-01-02, session `perf`)

## Live state now
- Evolved `parts: ["server", "ui"]` (`server,client,ui`, wire protocol **15**) from worktree
  `C:/resource/gongga/.worktrees/evolve-native-catalog` (detached at merge `9a73b067`, feature `2b26c1ee`).
- Stamp **`20270102-140344`**, phase chain `requested -> ready -> committed -> served -> settled` (`noticed: true`).
- Running processes and **worktrees that MUST NOT be deleted yet**:
  - `evolve-native-catalog` (KEEP until next evolve): server lock pid **872** (supervisor parent 27748), client lock pid **24664**, new leaf TUI pid **4724** all run from `.worktrees/evolve-native-catalog/.dev/evolve-20270102-140344/`.
  - `evolve-input-fix` (KEEP while pid **12416** lives): old leaf TUI 12416 still alive as parent of new TUI 4724.
  - `evolve-ui-latency` (KEEP while pid **12656** lives): TUI supervisor 12656 still alive.
  - Main checkout `target/debug` outer TUI pid 25520 still running (never build in main checkout).
- Local `main` is `9a73b067` (contains protocol-15 commit `1fc556c1` plus native catalog fix `2b26c1ee`); **not pushed** (`origin/main` behind, user has not asked to push).

## Post-evolve verification (`.dev/verify/2b26c1ee-post-native-catalog-live.json`)
Read-only probe with new staged client (`stamp 140344`, isolated `--client-home`, live UDP `127.0.0.1:9700`), probe exit code 0:
- 0 wire protocol mismatch notes, 0 panics, 0 ERROR, 0 `client is not reading` during probe.
- Server `command ran` `took`: `ls_outline` n=61 p50 **0.83 ms** / p90 **1.64 ms** / max **11.50 ms** (0 >30 ms; was 69–77 ms spikes pre-fix); `get_trajectory` n=20 p50 **3.94 ms** / p90 **4.55 ms** / max **5.70 ms** (0 >30 ms; was 86–151 ms spikes pre-fix).
- Pipe RTT: `ls_outline` p50 **10.29 ms** / max **23.57 ms**; `get_trajectory` (`range 1:40`) p50 **33.2 ms** while server `took` p50 3.94 ms (remaining ~29 ms is after `command ran` `took` measurement: reply serialization + `send_event` + pipe framing).
