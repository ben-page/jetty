# 0014. One client process per window; cross-window drops settled by the server

- Status: Accepted
- Date: 2026-12-06
- Deciders: owner, Claude session

## Context
Spec §5 and §7.1 need several windows: drag a tab out to open a window, drop it on another window to move it there. The owner approved one process per window on 2026-12-06.

- **One process cannot own the windows.** eframe 0.38.0 shuts the whole app down when the root viewport closes (`eframe-0.38.0/src/native/wgpu_integration.rs:1046-1051`). winit 0.30.13 cannot hide a Wayland window (`set_visible` is a no-op, `platform_impl/linux/wayland/window/mod.rs:253`). So closing the first window would close every window, with no hide-the-root workaround on Wayland.
- **Viewports do not fit `ClientApp`.** Deferred viewports need `Fn + Send + Sync` callbacks with the state behind a lock. Immediate viewports repaint the parent and child together (`egui-0.38.0/src/context.rs:4614-4700`). `ClientApp` (about 2,000 lines in `crates/jetty-ui/src/app*`) is one `&mut self` app.
- **The server already models a window as a connection.** `listener.rs` gives each connection a `WindowId`, and the router keeps a `Client` per window.
- **Wayland gives no global pointer position and no window positions** (`outer_position` is `NotSupported`, `winit .../wayland/window/mod.rs:263`), so a window cannot tell which window a tab was dropped on.

## Decision
- **One client process per OS window**, each with its own server connection. A new window is a new process: `jetty --attach-workspace ID`, spawned by the client with stdin closed and the activation token in `XDG_ACTIVATION_TOKEN` / `DESKTOP_STARTUP_ID` (eframe `request_activation_token` / `take_activation_token`) so it gets focus.
- **`Attach` handshake.** After `Hello` (variant 0, layout unchanged, so version mismatches still decode), the client must send `Attach(AttachTo)` within the existing 2 s handshake timeout, and the deadline covers the whole handshake. `AttachTo::Default` attaches the most recently detached workspace, else creates one. `AttachTo::Workspace(id)` attaches that workspace only if it exists and is detached; otherwise the server sends `WindowClosed` and the client exits. `PROTO_VERSION` is 3.
- **New Window** is the third `AttachTo` target: `NewWorkspace { cwd_from }` always creates a workspace whose one tab starts in that terminal's folder (resolved as for New Tab), and never takes a detached one; the client spawns `jetty --new-workspace [--cwd-from ID]`.
- **Drop claim through the server.** A tab released outside its window goes to the server (`DropTabOutside`). The server offers it to the other windows (`TabDropOffered`). The first window whose pointer entered it within `ENTER_SLACK` before the offer, or within the offer's `OFFER_TTL`, sends `ClaimDroppedTab`; the tab is inserted at the tab under the pointer, or appended. With no claim after `DROP_CLAIM_WINDOW`, the server sends `OpenWindow` to the source, which spawns the process. A source's only tab, dropped on another window, moves there and the source window closes (its scratch terminal ends, as when its last tab closes); released over no Jetty window, it does nothing.
- **Constants** (not yet tuned on a real compositor): server `DROP_CLAIM_WINDOW` 300 ms; client `OFFER_TTL` 250 ms, `ENTER_SLACK` 500 ms, `TOKEN_WAIT` 300 ms.
- **The scratch terminal** (one per window) is a field of the core `Workspace`, so it detaches with its window.

## Alternatives considered
- **egui multi-viewport in one process.** Loses on the evidence above: closing the root closes every window; `ClientApp` would be rewritten into per-viewport state; all viewports share one painter and present in turn on the main thread (`egui-wgpu-0.38.0/src/winit.rs:61`), with the frame-rate effect NOT MEASURED. It is the more expensive option, not the cheaper one.
- **Geometric hit-testing of the drop.** Works on X11 only, because Wayland reports no window positions. Rejected as the primary mechanism; Wayland is the owner's session.

## Consequences
- **Memory per window.** Each window carries a full client (wgpu device, atlas, fonts), and two clients share nothing. RSS from `ps -o rss` (KiB), release build, X11, 960x600 window, isolated dirs, one idle shell plus a hidden scratch terminal per window: one window 96,816 KiB (94.5 MiB); two windows 96,916 and 96,876 KiB; the server 5,764 KiB. The performance plan's gate is client RSS under 100,000,000 bytes, so the margin is about 0.9 MB for one window and 0.8 MB for two. Plan A measured 93,004 KiB on Wayland with one idle shell at 103x28 (`scripts/bench-idle-mem.sh`); backend, window size and the extra terminal all differ, so the two give no growth figure. A debug build measures about 126,000 KiB, so only release numbers count against the gate.
- **A drag-out to a new window waits up to `DROP_CLAIM_WINDOW` (300 ms)** when other windows exist; with none it starts at once. A new window costs a process start plus wgpu setup, NOT MEASURED.
- **The tray (§7.6) and the Overview need their own owner process.** No window is "the client" any more: closing a window must not end them.
- **Wayland drop timing is unverified.** The claim window and slack constants need a by-hand run on KWin Wayland; retune the constants (not the design) if it misses.
- **The protocol grew** `Attach`, `AttachTo::NewWorkspace`, `MoveTabToNewWindow`, `DropTabOutside`, `ClaimDroppedTab`, `ToggleScratch`, `PromoteScratch`, `OpenWindow`, `TabDropOffered`, `WorkspaceView::scratch`. Further window kinds (the switcher, spec §7.7) reuse `AttachTo` and `Model::attach_window_to`.
