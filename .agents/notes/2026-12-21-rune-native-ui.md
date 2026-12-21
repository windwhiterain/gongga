# Rune native front-end investigation (2026-12-21)

Status: research complete; implementation awaits approval. No product code changed.

## User decision (2026-12-21)

The TUI is the active UI; the Web UI is unused. Rune is wanted for a more Rust-native
front-end and to remove the Web UI's extra HTTP/WebSocket layer. The shared native +
WASM proposal below is superseded: the target is a native-only desktop front-end
that owns `gongga-client` directly, with the Web UI removed after the native path is
working. The TUI remains active and is the behavioural reference.

## Verdict

Rune is a credible engine for a Gongga desktop front-end. The recommended target is a native Gongga front-end that embeds Rune, keeps
`gongga-client` as the only client state machine, and replaces the unused Web UI.
It must not introduce WebAssembly or another HTTP/WebSocket transport.

Architecture feasibility is established by the current contracts. Build feasibility
on this checkout's Rust toolchain is not yet established; a pinned native/WASM smoke
build is the first implementation step.

## External findings

- OpenCode v2.6.0, released 2026-12-16, replaced Electron with Rust + Rune and ships
  the same application natively and in the browser. The official announcement names
  Metal, DX12, Vulkan and WebGPU in the linked project material.
  <https://opencode.ai/changelog/v2.6.0>
- Rune is MIT, pre-release, and explicitly asks consumers to pin an immutable `dev`
  revision. It has headless PNG rendering, element-tree dumps and scripted input.
  <https://github.com/anomalyco/rune>
  Inspected documentation revision: `781e2b6d87cd5f32d6f4365956fad4baaf24ee50`.
  Initial build pin: `3ed4d2b45efce6b40c8e495059f2f972b6cf31e1` (`dev` HEAD on
  2026-12-21); the earlier raw-documentation hash was not fetchable by Cargo.
- Rune has accessibility, native window/input, SVG/image and WebGPU features. Its
  default features are not suitable unchanged for every target; the application
  must select native and `wasm32` features explicitly.
- Rune has no releases yet. Its changelog describes output-affecting changes without
  an application code change, so upgrades require repinning and real rendering
  checks rather than trusting a semver range.
- OpenCode's application repository is MIT too, but its product architecture is tied
  to OpenCode's sessions, storage and plugins. Reusing Gongga's client is smaller
  and avoids maintaining a second protocol adapter.

## What the repository already provides

At `f44dd7aba6d34f2cb140a220160faf3927be9b36`:

- `crates/client/src/render_wire.rs` is the semantic rendering vocabulary shared by
  the TUI and browser. It already carries the current document, tool-call, rewind,
  paging, quota, completion, sticky-session and control frames.
- `crates/webui/web/model.js` handles the current `RenderMessage` variants; this is
  not an old server RPC protocol speaking JSON. The browser host relays JSON Lines
  unchanged and never parses frames, so transport-level drift is structurally
  prevented.
- `crates/webui/src/window.rs` owns the one-page/one-client lifecycle and turns the
  WebSocket into the client's stdin/stdout pipe.
- `crates/tui` is the reference for gestures, layout semantics, trimming and control
  frames. A Rune front-end must preserve those semantics rather than invent another
  interpretation of the wire.

The present Web UI's weakness is therefore its hand-written DOM/JavaScript rendering
and duplicated browser-side model, not an obsolete server command API. Replacing the
JavaScript model with Rust over the same wire addresses the maintenance problem
without changing the server or its protocol.

## Proposed shape

```text
native:
  gongga-desktop (Rune) -- JSON Lines --> gongga-client --> server

browser:
  Rune WASM in gongga-webui -- WebSocket --> gongga-webui -- JSON Lines --> gongga-client
```

- Add `crates/desktop` (`gongga-desktop`) as the native Rune host. It starts the
  client through `client::child`, exactly as the browser host does.
- Extract the wire vocabulary into a small front-end-usable crate so the shared Rust
  model does not need to pull the client's filesystem, SQLite, Tokio and process
  implementation into `wasm32`.
- Replace the browser's JavaScript model/view with the same Rust UI compiled to
  WebAssembly. Keep the existing Rust HTTP/WebSocket host and its loopback,
  one-page lifecycle unless the user separately approves changing those rules.
- Keep `gongga-client` as the only holder of server state and journal semantics.
  Neither front-end becomes another client daemon.

## Implementation checkpoint (2026-12-21)

- Added `crates/desktop` (`gongga-desktop`) with Rune pinned to
  `3ed4d2b45efce6b40c8e495059f2f972b6cf31e1`.
- The crate is a workspace member but not a default member. `gongga-bundle` has an
  opt-in `desktop` feature; its payload script adds the binary and its router adds
  `gongga desktop` only under that feature.
- The desktop starts `gongga-client` directly, with no HTTP/WebSocket/WASM path.
- Headless Rune rendering produced a real PNG and element tree with exit 0.
- A real server/client/desktop run used a worktree-owned temporary home. The desktop
  process was PID 48604, its direct client was PID 53044, and the client command line
  named only that temporary home, server, key and client home. The desktop consumed
  five real render frames; Ctrl+Q closed the client with exit code 0.
- Web UI removal is deferred until native controls reach parity. The TUI remains the
  default and behavioural reference.

## Native parity checkpoint (2026-12-21)

- Added session selection gestures, sticky/delete actions, multi-pane transcript,
  tool-call folding, entry copy, quota/server labels and measured viewport paging.
- Completion uses the client's UTF-8 byte-range application and physical key
  interception. Scripted logical Tab is consumed by Rune's text editor, so the
  wall-clock script verifies submission and session creation but not physical Tab.
- A real server/client/desktop run submitted `/new_session{"id":"native_test",
  "config":{}}`; SQLite returned `[(1, 'native_test')]`.
- Headless rendering remained green after the control pass. Web UI removal still
  waits for the remaining native parity work.

## Web UI removal (2026-12-21)

The user asked to finish the migration. `crates/webui`, its six notes and its
workspace entries are removed. The default build has only the TUI front-end; the
Rune desktop remains opt-in through the bundle's `desktop` feature. References in
client/protocol notes now point at the desktop contract.

Physical Tab completion is implemented before text editing. The harness cancels
foreground SendKeys probes, so that one input path remains manually verifiable;
completion candidates, UTF-8 application, real submission and SQLite session
creation are verified.

## Approval choices

1. **Shared native + WASM replacement (recommended).** One Rust UI, one model,
   native performance and protocol freshness together. Largest rewrite; preserves
   browser access and the current client contract.
2. **Native-only first.** Add `gongga-desktop`, leave the current Web UI unchanged.
   Fastest useful native result, but does not repair the Web UI's duplicated model.
3. **Repair the JavaScript UI only.** Lowest engine risk, but no native rendering and
   the same long-term duplication remains.

Distribution also needs a decision: keep the native UI standalone, consistent with
the current decision that only the terminal ships in the bundle, or add
`gongga-desktop` to the bundle as a new user-facing route.

## Proposed verification after approval

- Pin Rune and compile a native hello window plus the browser hello target before
  building the full UI.
- Run the real `gongga-client` against a server with a worktree-owned temporary home;
  inspect actual frames and database rows, not mocked messages.
- Use Rune's headless PNG/element-tree output for deterministic visual evidence and
  a real native process for window/input lifecycle evidence.
- Exercise UTF-8 byte cursors, IME, completion, streaming replacement, tool-call
  folding, paging, session selection and client shutdown.
- Run the repository's required build, formatting, comments, test-layout, skill and
  ship gates that apply to the final changes. No Rust tests are to be written.
