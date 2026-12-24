# Link target existence filtering (verdict A)

- User instruction: `link识别的时候要检查目标文件存在性，不存在就不识别`; chosen option **A** (local synchronous existence check, remote paths stay lexical).
- Branch: `feat/link-existence`; worktree: `.worktrees/link-existence`; base `main` = `78381224`.
- `client::link::LinkCheck` resolves each candidate: `OpenUrl` allowed, `OpenPath` only when `path.exists()`, `FetchPath` allowed without a peer probe, unresolved target dropped.
- `span_pieces` / `text_pieces` take `&LinkCheck`; missing local paths get no link target. TUI and Desktop render rejected `SpanClass::Link` as plain `Text` (no link ink/hit range).
- TUI `Log` keeps `document_rows` for link rebuilds and shares one `Rc<LinkContext>` with its entries; `Layout` place changes or link reconfiguration replace the context and reflow link ink/ranges. `Panes::layout` feeds `Listed` places; `Tui::configure_links` feeds server locality/local cwd.
- Desktop `entry_view` builds `LinkCheck` from `state.model.sessions`, `state.server_local`, and `state.local_cwd`, then threads it through prose/plain/summary/call rendering.
- Checks happen on row build/refold, not per frame; no polling/cache. Remote missing files remain links under verdict A and fail when fetched.
- Evidence drivers: `.dev/verify_desktop_links.py` (existing URL/local/file:/:line positives; missing relative/absolute/semantic-link negatives; remote R3 and peer relative regressions), `.dev/verify_tui_link_smoke.py` (remote snapshot marker, local existing marker, missing click unfolds plain row).
- `SPEC.md` unchanged; no new Rust tests; no new dependencies or budgets.
