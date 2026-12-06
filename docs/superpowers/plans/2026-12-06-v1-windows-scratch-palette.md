# V1 Multiple Windows, Scratch Terminal and Command Palette Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Several Jetty windows at once: drag a tab out to open a new window, drop it on another window to move it there,
and "Move Tab to New Window" from the keyboard. Each window gets one drop-down scratch terminal (Quake-style, F12), and a
command palette lists every action with its shortcut.

**Architecture:** One client process per window (decision 1 below), each with its own connection; the protocol's
handshake gains an attach target, so a spawned window process opens a named workspace. Moves between windows are model
operations in `jetty-core`, done by the router. A drop onto another window is settled through the server, because
Wayland gives no global pointer position: the window that sees the pointer enter just after the release claims the
tab. The scratch terminal is a field of the core `Workspace`, so it detaches with it. The UI draws it over the top of
the pane area. The palette is a pure filter-and-rank model in `jetty-ui` fed by `PaletteSource` trait objects.

**Tech Stack:** Rust 1.100, edition 2024; eframe/egui/egui-wgpu 0.38.0 (winit 0.30.13); postcard 1; crossbeam-channel 0.5;
serde_json 1 (persist only). No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` §5.1–5.2, §7.1, §7.7, and
`docs/superpowers/specs/2026-12-05-v1-slice-design.md` §6.1–6.3 (launch rule, protocol, client UI). Owner decisions:
issue #17 and its 2026-12-06 comment (scratch terminal instead of floating panes). Binding:
`docs/engineering/standards.md`, ADR-0001…0013.

## Owner decisions — approved

The owner approved every recommendation in this plan on 2026-12-06 (one review of all five v1 plans). Treat each "decision to confirm with the owner" below as **decided to the recommendation**; Task 0/pre-flight still verifies the facts each one rests on, and a fact that turns out false reopens that decision (stop and ask).

Decided: D1 one client process per window, D2 cross-window drop by claim through the server (300 ms), D3 F12 scratch / Ctrl+Shift+P palette (others unbound), D4 one global scratch height in client state, D5 scratch edges as recommended. The parent spec is amended for D1 (§5) and for the scratch terminal replacing floating panes (§5.1, §7.1); Task 12 only checks those amendments.

## Decisions to confirm with the owner (before Task 1)

1. **One client process per window (recommended)** rather than one process with several egui viewports.
   - Evidence (pinned versions):
     - eframe 0.38.0 shuts the whole app down when the root viewport is closed (`eframe-0.38.0/src/native/wgpu_integration.rs:1046-1051`).
     - winit 0.30.13 cannot hide a Wayland window (`set_visible` is a no-op, `platform_impl/linux/wayland/window/mod.rs:253`).
     - So in one process, closing the first window closes every window, and Wayland offers no hide-the-root workaround.
     - Deferred viewports need `Fn + Send + Sync` callbacks with the state behind a lock. Immediate viewports repaint the parent and the child together (`egui-0.38.0/src/context.rs:4614-4700`).
     - `ClientApp` (about 2,000 lines across `crates/jetty-ui/src/app*`) is one `&mut self` app; splitting it into per-viewport state is a rewrite.
     - Every viewport shares one painter and presents in turn on the main thread (`egui-wgpu-0.38.0/src/winit.rs:61`). The effect of several vsynced surfaces on frame rate is NOT MEASURED.
     - The server already treats one connection as one window: `listener.rs` gives each connection a `WindowId`, and the router keeps a `Client` per window.
     - eframe 0.38.0 can hand focus to a spawned process: `Frame::request_activation_token` and `take_activation_token` (`epi.rs:920-961`), and egui-winit reads `XDG_ACTIVATION_TOKEN` / `DESKTOP_STARTUP_ID` when it creates the window (`egui-winit-0.38.0/src/lib.rs:2403`).
   - Costs:
     - Memory: each window carries a full client (wgpu device, atlas, fonts); the Plan A gate is under 100 MB per window.
     - Each new window costs a process start plus wgpu setup, NOT MEASURED.
     - The parent spec §5 diagram says "one process, N OS windows" and needs amending (Task 12).
     - The tray (§7.6, another plan) then needs an owner other than "the client".
   - Cheaper alternative: none. Single-process is the more expensive option here, not the cheaper one.
2. **Cross-window drop by claim through the server (recommended).** A tab released outside its window is offered to the
   other windows. The first window whose pointer entered it within 500 ms before the offer (or within the offer's
   250 ms life) claims it, and the tab is inserted at the tab under the pointer, or appended. With no claim after
   300 ms, the tab opens in a new window. The source window keeps at least one tab; a drag-out of its only tab does
   nothing. Release inside the own window but off the tab bar cancels the drag.
   - Cost: up to 300 ms more before a new window starts when other Jetty windows are open (none when no other window is open).
   - Alternative: geometric hit-testing. It works on X11 only, because Wayland reports no window positions (`outer_position` is `NotSupported`, same file `:263`).
3. **Default shortcuts:**
   - F12 toggles the scratch terminal (bare F12 then never reaches programs).
   - Ctrl+Shift+P opens the palette (as in Windows Terminal).
   - "Move Tab to New Window", "Promote Scratch to Tab", "Close Window" and "Quit and End Everything" are unbound by default and reachable from the palette and the menus. Konsole binds "detach tab" to Ctrl+Shift+L, if the owner wants a chord.
4. **Scratch height memory:** one global value, saved by the client in `$XDG_STATE_HOME/jetty/client-state.json` through
   a new `ClientStateStore` port (recommended). The default is 0.40 of the pane area, clamped to 0.15..=0.90.
   - Cheaper alternative: keep the height per workspace in the server's memory. It needs no file and no port, and it is forgotten when the server exits.
5. **Scratch lifecycle edges:**
   - When the last tab closes, the window closes and its scratch terminal is ended too; its session goes to Recently closed.
   - The scratch appears instantly, with no slide animation.
   - It drops below the tab bar, so the tabs stay clickable.
   - Clicking a pane under it moves keyboard focus there and leaves the scratch shown.

## Global Constraints

- **Standards in full:**
  - `jetty-core` stays pure (no I/O, threads, OS, GUI, serde);
  - `thiserror` in libraries, `anyhow` only in `apps/*`, `tools/*` and tests;
  - no `unwrap`/`expect` outside tests except documented invariants;
  - rustdoc on public items; `#![forbid(unsafe_code)]`;
  - `bash scripts/check.sh` (fmt, clippy `-D warnings`, test, `cargo deny check`) before every commit;
  - Conventional Commits scoped by crate.
- **Vocabulary (ADR-0006):** window, workspace, tab, terminal, session; UI copy says "Scratch Terminal", "Promote to
  Tab", "Move Tab to New Window", "Command Palette". The Overview (another plan) labels the scratch terminal `scratch`.
- **The UI touches no filesystem and spawns no process itself:** state saving and window launching are injected from
  `apps/client` (`ClientStateStore`, `OpenWindow`), as `StartServer` already is. Saves run off the UI thread.
- **Nothing blocks the render loop or a PTY read loop;** palette entries are built when the palette opens and re-ranked
  only when the query changes; scratch geometry is recomputed only when the area, height or visibility changes.
- **Protocol (ADR-0012, Wire evolution):** append-only. This plan bumps `PROTO_VERSION` once, to the next free number
  (3 at the time of writing). It appends `ClientMsg::{Attach, MoveTabToNewWindow, DropTabOutside, ClaimDroppedTab,
  ToggleScratch, PromoteScratch}`, `ServerMsg::{OpenWindow, TabDropOffered}`, the field `WorkspaceView::scratch`, and the
  new types `AttachTo` and `ScratchView`. Golden bytes are updated in the same commit.
- **Handshake:** `Hello` stays variant 0 with an unchanged layout, so version mismatches still decode. `Attach` is
  required as the next message, within the existing 2 s `HANDSHAKE_TIMEOUT`.
- **Launch rule (slice §6.1) unchanged:** `AttachTo::Default` attaches the most recently detached workspace, else
  creates `workspace-N`. `AttachTo::Workspace(id)` attaches that workspace only if it exists and is detached; otherwise
  the server sends `WindowClosed` and the client exits.
- **One workspace per window** in this plan; the switcher and auto-workspace-per-repo (§7.7) belong to the git and
  workspaces plan. Nothing here assumes a window's workspace never changes: `AttachTo` and `Model::attach_window_to`
  are what the switcher will reuse.
- **Wayland:** apps cannot place windows. A new window opens wherever the compositor puts it (owner-accepted).
- **Timing constants (tuned in Task 11's GUI check, then kept):** server `DROP_CLAIM_WINDOW = 300 ms`; client
  `OFFER_TTL = 250 ms`, `ENTER_SLACK = 500 ms`, `TOKEN_WAIT = 300 ms`.
- **Scratch height:** fraction of the pane area, `DEFAULT_SCRATCH_HEIGHT = 0.40`, clamped to
  `MIN_SCRATCH_HEIGHT = 0.15..=MAX_SCRATCH_HEIGHT = 0.90`, never fewer than 2 rows; NaN or infinite means the default.
- **Latency gate (standards §3):** this plan touches `ui`, `server` and `protocol`. Run `scripts/perf-latency.sh` with
  `LATENCY_TARGET` set to a Jetty preset if `latency-probe` has one by then (issue #3); otherwise write NOT MEASURED and
  cite #3.
- **ADR numbers** are taken at merge time (next free in `docs/adr/`).
- **Parallel execution:** this plan may run alongside `2026-12-06-v1-fixes-and-hardening.md`,
  `2026-12-06-v1-performance.md`, `2026-12-06-v1-shell-integration-and-profiles.md` and
  `2026-12-06-v1-agent-subsystem.md`.
  - Never base work on their unlanded branches.
  - Rebase before Task 12 and re-read every file both branches changed.
  - `PROTO_VERSION` and ADR numbers take the next free value at rebase.
  - Protocol variants are re-appended after whatever landed first, and the golden bytes are regenerated.
  - Likely overlaps are flagged in the file map below.

### File map (what each task touches; ⚠ = likely overlap with a parallel plan)

| Task | Creates | Modifies |
|---|---|---|
| 1 | `crates/jetty-core/src/lifecycle/windows.rs` | `crates/jetty-core/src/lifecycle.rs` ⚠ (agent status, profiles, fixes #29) |
| 2 | `crates/jetty-core/src/lifecycle/scratch.rs` | `crates/jetty-core/src/model.rs` ⚠, `lifecycle.rs` ⚠, `lib.rs` ⚠ |
| 3 | `crates/jetty-core/src/client_state.rs`, `crates/jetty-persist/src/client_state.rs`, `crates/jetty-persist/src/atomic.rs` | `crates/jetty-core/src/{ports.rs,lib.rs}` ⚠, `crates/jetty-persist/src/{store.rs,lib.rs}` |
| 4 | — | `crates/jetty-protocol/src/{messages.rs ⚠, lib.rs ⚠, caps.rs}`, `crates/jetty-protocol/tests/{golden.rs ⚠, external_construction.rs}` |
| 5 | `crates/jetty-server/tests/windows.rs` (one test) | `crates/jetty-server/src/{listener.rs, client.rs, router.rs ⚠}`, `crates/jetty-server/tests/{common/mod.rs ⚠, security.rs}`, `tools/jetty-drainbench/src/main.rs` ⚠ (performance), `crates/jetty-ui/src/{conn.rs, app.rs ⚠, app/session.rs ⚠}`, `apps/client/src/main.rs` ⚠ |
| 6 | `crates/jetty-server/src/router/windows.rs` | `crates/jetty-server/src/{router.rs ⚠, router/commands.rs ⚠}`, `tests/{common/mod.rs ⚠, windows.rs}` |
| 7 | `crates/jetty-server/tests/scratch.rs` | `crates/jetty-server/src/{router.rs ⚠, router/commands.rs ⚠, view.rs ⚠ (fixes #26)}`, `tests/common/mod.rs` ⚠ |
| 8 | — | `crates/jetty-config/src/keys.rs` ⚠ (profiles actions, fixes #29 pane-resize actions) |
| 9 | `crates/jetty-ui/src/palette.rs` | `crates/jetty-ui/src/{lib.rs, app.rs ⚠, app/commands.rs ⚠, menus.rs ⚠}`, `apps/client/src/main.rs` ⚠ |
| 10 | `crates/jetty-ui/src/scratch.rs`, `crates/jetty-ui/src/app/scratch.rs` | `crates/jetty-ui/src/{lib.rs, app.rs ⚠, app/view.rs ⚠ (performance), app/pointer.rs ⚠ (fixes #24), app/commands.rs ⚠, app/session.rs ⚠, menus.rs ⚠}`, `apps/client/{Cargo.toml, src/main.rs}` ⚠ |
| 11 | `crates/jetty-ui/src/tab_drag.rs`, `crates/jetty-ui/src/app/windows.rs` | `crates/jetty-ui/src/{lib.rs, tabs.rs ⚠ (agent status markers), menus.rs ⚠, app.rs ⚠, app/session.rs ⚠, app/view.rs ⚠, app/commands.rs ⚠}`, `apps/client/src/main.rs` ⚠ |
| 12 | `docs/adr/NNNN-one-client-process-per-window.md` | `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` (§5 diagram, §5.1, §7.1), this plan (rulings) |

## Review Focus

1. **The last tab closes, or the scratch shell exits by itself, while the scratch is hidden.** The window closes and
   the scratch is ended with it (its session recorded). A scratch that exited leaves no stale overlay, and the next
   toggle starts a fresh one → Task 2 tests `closing_last_tab_ends_the_scratch_too` and
   `scratch_exit_clears_it_and_next_toggle_starts_fresh`; Task 7 test `scratch_exit_clears_it_from_the_view`.
2. **A drop that no window claims** (released over the desktop or a non-Jetty window), including the only tab. A new
   window opens only when the source keeps a tab, and nothing is lost → Task 6 tests `unclaimed_drop_opens_a_new_window`
   and `unclaimed_drop_of_the_only_tab_does_nothing`.
3. **The spawned window never arrives, or its workspace is taken first** (spawn failure, a racing launch). The tab is not
   lost: its workspace is an ordinary detached one that the next launch reopens, and an explicit attach to a shown
   workspace closes cleanly → Task 1 test `moved_tab_workspace_waits_detached_for_its_window`; Task 6 test
   `attach_to_a_shown_workspace_is_refused`; Task 11 test `open_window_failure_shows_a_notice` (logic level).
4. **Races around a drop:** two windows claim, the source claims its own tab, the source disconnects mid-offer, or a
   tab id from another workspace is sent. First valid claim wins and the rest are ignored → Task 6 tests
   `second_claim_is_ignored`, `claim_from_the_source_window_is_ignored`, `source_leaving_cancels_the_drop`,
   `drop_of_a_tab_from_another_workspace_is_ignored`.
5. **Keystrokes going to the wrong terminal** when the scratch is shown, hidden or exits, or the user clicks a pane
   under it → Task 10 test `key_target_follows_scratch`; Task 7 test `scratch_is_pushed_only_while_shown`.

## Pre-flight (before Task 1)

- [x] In `~/.cargo/registry/src/*/egui-0.38.0`, confirm:
  - `DragAndDrop::payload::<T>` is still set in the frame where the pointer is released; it is cleared in `on_end_pass`, `src/drag_and_drop.rs:54-60`;
  - `InputState::pointer` offers `any_released`, `any_down`, `latest_pos`;
  - `Context::content_rect` exists (`context.rs:3442`).
- [x] In `eframe-0.38.0/src/epi.rs`, confirm `Frame::request_activation_token` and `Frame::take_activation_token`. In
  `winit-0.30.13/src/platform/startup_notify.rs:97-100`, confirm `set_activation_token_env` sets both
  `XDG_ACTIVATION_TOKEN` and `DESKTOP_STARTUP_ID`.
- [x] Re-run the file-size check: `wc -l crates/jetty-core/src/lifecycle.rs crates/jetty-ui/src/app.rs
  crates/jetty-server/src/router.rs`. The new code goes into the child modules named below, not into these files.
- [x] Record any mismatch as a ruling in this plan before acting on it.

---

### Task 1: Core — move tabs between workspaces; attach a named workspace

**Files:** create `crates/jetty-core/src/lifecycle/windows.rs` (a child module of `lifecycle`, so it reaches `Model`'s
private fields); modify `crates/jetty-core/src/lifecycle.rs`.

**Interfaces (Produces):**
```rust
// lifecycle.rs (private helpers shared by windows.rs and scratch.rs)
fn create_workspace(&mut self, shown_in: Option<WindowId>, detached_at: Option<u64>) -> WorkspaceId; // free `workspace-N` name; pushes onto `detached` when shown_in is None
fn retire_if_empty(&mut self, ws: WorkspaceId, now_unix: u64, fx: &mut Vec<Effect>);         // no tabs left: remove it, drop from `detached`, CloseWindow(shown_in); Task 2 adds the scratch ending
// windows.rs
impl Model {
    /// Moves `tab` out of `from` into a new detached workspace for a new window. `None` (and no change) when `from`
    /// or `tab` is unknown or `tab` is `from`'s only tab.
    pub fn move_tab_to_new_workspace(&mut self, from: WorkspaceId, tab: TabId, now_unix: u64) -> Option<(WorkspaceId, Vec<Effect>)>;
    /// Moves `tab` from `from` to `to` at `index` (clamped; `None` appends) and makes it `to`'s active tab. Refused
    /// (no effects) when either is unknown, `from == to`, or `tab` is not in `from`. A source left with no tabs is
    /// retired (its window closes).
    pub fn move_tab_to_workspace(&mut self, from: WorkspaceId, tab: TabId, to: WorkspaceId, index: Option<usize>, now_unix: u64) -> Vec<Effect>;
    /// Shows detached workspace `ws` in window `w`. `None` when `ws` is unknown or shown elsewhere.
    pub fn attach_window_to(&mut self, w: WindowId, ws: WorkspaceId) -> Option<Vec<Effect>>;
}
```
`end_one`'s workspace-removal branch and `attach_window`'s creation both switch to these helpers (behaviour unchanged;
the existing lifecycle tests prove it).

- [x] **Step 1: Shared test support.** Move `w`, `spawned` and `first_terminal` out of `lifecycle::tests` into
  `#[cfg(test)] pub(super) mod test_support` in `lifecycle.rs`. Run `cargo test -p jetty-core`: same count as before,
  Failed: 0.
- [x] **Step 2: Failing tests** in `windows.rs` (state: `attach_window` twice plus `new_tab`, as
  `two_attaches_never_share_a_workspace` builds it):
  - `move_tab_to_new_workspace_creates_a_detached_workspace`: the source has 2 tabs. The result workspace is named `workspace-3` (lowest free), holds exactly the moved tab, and has `shown_in == None`. The source has 1 tab and the effects contain `WorkspaceChanged(source)`.
  - `moved_tab_workspace_waits_detached_for_its_window`: after the move, `attach_window(w9, now)` (the plain launch rule) returns the new workspace. Nothing is lost if the spawned window never connects.
  - `move_only_tab_to_new_workspace_is_refused`: returns `None`, and the model is unchanged.
  - `move_tab_to_workspace_inserts_and_activates`: index `Some(0)` puts it first and makes it active. `None` appends. `Some(99)` clamps to the end. The moved tab keeps its layout, focus and `custom_title`.
  - `moving_the_last_tab_retires_the_source`: effects contain `CloseWindow(source window)`; `workspace(source)` is `None`; the source is not in the detached list (a later `attach_window` creates a fresh workspace).
  - `move_to_same_or_unknown_workspace_is_refused`: `from == to`, an unknown `to`, or a tab of a third workspace each give no effects.
  - `attach_window_to_takes_a_detached_workspace_only`: a detached `ws` gives `Some` and is shown in `w`. Its id then never comes back from `attach_window`. A shown `ws` or an unknown id gives `None`.
- [x] **Step 3:** Run `cargo test -p jetty-core windows`. Expected: FAIL (methods missing).
- [x] **Step 4:** Implement in `windows.rs` plus the two helpers in `lifecycle.rs`.
- [x] **Step 5:** Run `cargo test -p jetty-core`. Expected: every old and new test passes; report the counts.
- [x] **Step 6:** Commit `feat(jetty-core): move tabs between workspaces; attach a named workspace`.

### Task 2: Core — the scratch terminal

**Files:** create `crates/jetty-core/src/lifecycle/scratch.rs`; modify `crates/jetty-core/src/model.rs`,
`crates/jetty-core/src/lifecycle.rs`, `crates/jetty-core/src/lib.rs` (export `Scratch`).

**Interfaces (Produces):**
```rust
// model.rs
/// A window's drop-down terminal. It belongs to the workspace, so it detaches with it.
pub struct Scratch { pub terminal: TerminalId, pub shown: bool }   // Clone, Copy, Debug, PartialEq, Eq
pub struct Workspace { /* existing fields */ pub scratch: Option<Scratch> }
impl Workspace {
    /// Every terminal in the workspace: tabs in order (layout reading order), then the scratch terminal.
    pub fn terminals(&self) -> Vec<TerminalId>;
}
// scratch.rs
impl Model {
    /// No scratch yet: starts one, shown. Its folder is the active tab's focused terminal's known folder, else
    /// `fallback_cwd`. Otherwise flips `shown`. Unknown `ws`: no effects.
    pub fn toggle_scratch(&mut self, ws: WorkspaceId, fallback_cwd: Option<String>) -> Vec<Effect>;
    /// Turns the scratch terminal into a new last tab (active, focused) and clears `scratch`; the next toggle starts
    /// a fresh one. No scratch: no effects.
    pub fn promote_scratch(&mut self, ws: WorkspaceId) -> Vec<Effect>;
}
```
Lifecycle changes in `lifecycle.rs`:
- `detach_window` sets `scratch.shown = false`.
- `end_one` finds a terminal's workspace by `Workspace::terminals()`. If the terminal is that workspace's scratch, it clears `scratch` and emits `WorkspaceChanged`, and the workspace stays.
- `retire_if_empty` ends a remaining scratch terminal: `KillTerminal` plus a Recently closed record.
- `quit_all` already kills every terminal.

- [x] **Step 1: Failing tests** in `scratch.rs` (state: one attached workspace; use `set_cwd` for the focused
  terminal's folder):
  - `first_toggle_starts_a_shown_scratch_in_the_focused_terminals_folder`: effects are `SpawnTerminal { cwd: Some("/w") }` and `WorkspaceChanged`. `scratch == Some(Scratch { shown: true, .. })`, and `tabs.len()` is unchanged.
  - `first_toggle_uses_the_fallback_only_without_a_known_folder` (mirrors `split_uses_the_fallback_only_when_the_target_has_no_cwd`).
  - `later_toggles_flip_visibility_without_spawning`: the second toggle gives `shown == false`, the third `true`, and no `SpawnTerminal`.
  - `the_scratch_keeps_its_own_folder`: after `set_cwd(focused, "/other")`, toggling never changes the scratch terminal's `cwd`.
  - `detach_hides_the_scratch_and_keeps_it_running`: after `detach_window` and `attach_window`, the same scratch terminal is there with `shown == false`, and no `KillTerminal`.
  - `promote_scratch_makes_it_the_active_last_tab`: the new tab's layout is a leaf of the old scratch terminal, focused and active; `scratch == None`; the next toggle spawns a new terminal id.
  - `scratch_exit_clears_it_and_next_toggle_starts_fresh`: `terminal_exited(scratch)` clears `scratch`, records a session and emits `WorkspaceChanged`, not `CloseWindow`.
  - `closing_last_tab_ends_the_scratch_too`: closing the only tab while a hidden scratch runs gives `KillTerminal(scratch)`, `CloseWindow` and two Recently closed records, and leaves no terminal in the model.
  - `workspace_terminals_lists_tabs_then_scratch`.
- [x] **Step 2:** Run `cargo test -p jetty-core scratch`. Expected: FAIL.
- [x] **Step 3:** Implement.
- [x] **Step 4:** Run `cargo test -p jetty-core`. Expected: all pass, with counts.
- [x] **Step 5:** Commit `feat(jetty-core): one scratch terminal per workspace`.

### Task 3: Client state port and its JSON store

**Files:** create `crates/jetty-core/src/client_state.rs`; modify `crates/jetty-core/src/ports.rs` and `lib.rs`. Create
`crates/jetty-persist/src/client_state.rs` and `crates/jetty-persist/src/atomic.rs`; modify
`crates/jetty-persist/src/store.rs` (use `atomic::write_atomic`) and `lib.rs`.

**Interfaces (Produces):**
```rust
// jetty-core client_state.rs
pub const DEFAULT_SCRATCH_HEIGHT: f32 = 0.40;
pub const MIN_SCRATCH_HEIGHT: f32 = 0.15;
pub const MAX_SCRATCH_HEIGHT: f32 = 0.90;
/// Client preferences remembered across launches (not settings: the user never edits them).
pub struct ClientState { pub scratch_height: f32 }          // Clone, Copy, Debug, PartialEq; Default = DEFAULT_SCRATCH_HEIGHT
impl ClientState { pub fn with_scratch_height(self, fraction: f32) -> Self; } // clamps; NaN/inf → DEFAULT
// jetty-core ports.rs
/// Persistence of [`ClientState`]. Called off the UI thread; a missing store loads as the default.
pub trait ClientStateStore {
    fn load(&self) -> Result<ClientState, StoreError>;
    fn save(&self, state: &ClientState) -> Result<(), StoreError>;
}
// jetty-persist
pub struct JsonClientStateStore; impl JsonClientStateStore { pub fn new(dir: &Path) -> Self; } // `<dir>/client-state.json`, {"version":1,"scratch_height":f32}
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()>; // atomic.rs: private dir, temp file, rename (moved from store.rs)
```

- [x] **Step 1: Failing tests:**
  - core `scratch_height_is_clamped_and_sanitized`: 0.0 → 0.15, 2.0 → 0.90, NaN → 0.40, ∞ → 0.40, 0.5 → 0.5.
  - persist `client_state_round_trips`.
  - persist `missing_client_state_loads_default`.
  - persist `corrupt_client_state_is_moved_aside` (mirror the session store's quarantine test).
  - persist `loaded_height_is_clamped`: the file says 7.0, the load gives 0.90.
- [x] **Step 2:** Run `cargo test -p jetty-core -p jetty-persist`. Expected: FAIL.
- [x] **Step 3:** Implement. The session store's existing tests must still pass after `write_atomic` moves.
- [x] **Step 4:** Run the same command. Expected: all pass, with counts.
- [x] **Step 5:** Commit `feat(jetty-persist): remembered client state (scratch height)`.

### Task 4: Protocol — attach target, window moves, scratch

**Files:** modify `crates/jetty-protocol/src/messages.rs`, `lib.rs`, `caps.rs`, `tests/golden.rs`, and
`tests/external_construction.rs`.

**Interfaces (Produces):** each new type is `#[non_exhaustive]`, derives `Serialize, Deserialize, Clone, Debug,
PartialEq`, and is appended after the existing items.
```rust
/// Which workspace a new connection's window shows. Later variants (the switcher, the Overview) append.
pub enum AttachTo { Default, Workspace(WorkspaceId) }            // Default derive → Default
/// A workspace's scratch terminal.
pub struct ScratchView { pub term: TerminalId, pub shown: bool }  // + Default, Eq
pub struct WorkspaceView { /* existing */ pub scratch: Option<ScratchView> }
pub enum ClientMsg { /* existing */
    /// Second message, right after `Hello`: what this window shows.
    Attach { to: AttachTo },
    /// Move a tab of this window's workspace into a new window.
    MoveTabToNewWindow { tab: TabId },
    /// A tab was dragged out and released outside this window.
    DropTabOutside { tab: TabId },
    /// This window takes a tab offered with `TabDropOffered`, at `index` (`None` appends).
    ClaimDroppedTab { tab: TabId, index: Option<u32> },
    /// Show or hide this window's scratch terminal (starting it the first time).
    ToggleScratch,
    /// Turn this window's scratch terminal into a tab.
    PromoteScratch,
}
pub enum ServerMsg { /* existing */
    /// Open a new window (a new client process) showing `workspace`.
    OpenWindow { workspace: WorkspaceId },
    /// Another window released `tab` outside itself; claim it if the pointer just entered this window.
    TabDropOffered { tab: TabId },
}
pub const PROTO_VERSION: u32 = 3; // doc line: "- 3: Attach handshake, tab moves between windows, scratch terminal."
```

- [x] **Step 1: Failing tests:**
  - golden `proto_version_is_3` (replaces `proto_version_is_2`).
  - golden `client_messages_are_pinned` and `server_messages_are_pinned` gain `Attach { to: AttachTo::Workspace(7) }`, `ClaimDroppedTab { tab: 5, index: Some(2) }`, `OpenWindow { workspace: 7 }`, and a `Workspace` view with `scratch: Some(ScratchView { term: 9, shown: true })`. Write the expected bytes after reading the postcard output once, then check them by hand against variant indices: `Attach` is `ClientMsg` index 22, `OpenWindow` is `ServerMsg` index 9 (verify before acting by counting the enum).
  - `messages.rs` round-trip lists include every new variant.
  - `external_construction.rs` builds `ScratchView`, `WorkspaceView { scratch }` and `AttachTo::Workspace` from outside the crate.
  - caps `validate_accepts_new_messages`: each new client message passes `validate_client_msg`.
- [x] **Step 2:** Run `cargo test -p jetty-protocol`. Expected: FAIL.
- [x] **Step 3:** Implement. `validate_client_msg` falls through for the new variants; there is nothing to cap: index
  and ids are fixed-size, and the server clamps `index`.
- [x] **Step 4:** Run `cargo test --workspace`. Expected: all pass. The server and UI still build: their `match`es have
  wildcard arms, and `WorkspaceView` is built through `Default`.
- [x] **Step 5:** Commit `feat(jetty-protocol): attach target, tab moves between windows, scratch terminal (proto 3)`.

### Task 5: The `Attach` handshake, server and every client

**Files:**
- `crates/jetty-server/src/listener.rs`: read `Attach` after sending `Welcome`, under the same timeout.
- `crates/jetty-server/src/client.rs`: `ClientLink` gains `pub(crate) attach: AttachTo`, and `start` takes it. The reader thread treats a later `Attach` like `Hello` (ignored).
- `crates/jetty-server/src/router.rs`: `attach` honours the target.
- `crates/jetty-server/tests/common/mod.rs`: `ClientOptions` gains `attach: AttachTo` (default `Default`); `TestClient::connect` and `TestServer::drop` send `Attach` right after `Hello`.
- `crates/jetty-server/tests/security.rs`.
- `tools/jetty-drainbench/src/main.rs`: `Client::connect` sends `Attach { to: Default }` after `Hello`.
- `crates/jetty-ui/src/conn.rs`, `crates/jetty-ui/src/app.rs`, `crates/jetty-ui/src/app/session.rs`.
- `apps/client/src/main.rs`.

**Interfaces:**
- Consumes: Task 1 `Model::attach_window_to`; Task 4 `AttachTo`, `ClientMsg::Attach`.
- Produces:
  ```rust
  // jetty-ui conn.rs
  pub fn new(transport: T, attach: AttachTo, repaint: Box<dyn Fn() + Send>) -> Result<Self, UiError>; // queues Hello then Attach
  pub fn connect_or_start_server(start: impl FnOnce() -> io::Result<()>, attach: AttachTo, repaint: Box<dyn Fn() + Send>) -> Result<Connection<SocketTransport>, UiError>; // and connect_or_start_at likewise
  // jetty-ui app.rs
  pub struct AppOptions { /* existing */ pub attach: AttachTo }
  // apps/client: hidden option `--attach-workspace ID` (u64) → AttachTo::Workspace(ID.into()); default AttachTo::Default
  ```
- Router rule: `AttachTo::Workspace(id)` with `attach_window_to == None` gives `close_window(w)` (`WindowClosed`, then the connection ends). The client already exits on `ConnState::Closed`. `restart()` after a lost server always reconnects with `AttachTo::Default`: the old server's ids mean nothing.

- [x] **Step 1: Failing tests:**
  - security `client_that_never_sends_attach_does_not_block_others`: a raw stream sends `Hello` only, and a second client still attaches within `LIVENESS` (mirror `silent_client_does_not_block_others`).
  - security `first_message_after_hello_must_be_attach`: `Hello` then `QuitAll` gets no workspace, the connection ends, and the server keeps running for a normal client.
  - ui conn `attach_follows_hello`: `sent[0]` is `Hello`, `sent[1] == Attach { to }`.
  - client main `parses_attach_workspace`: `["--attach-workspace", "7"]` → `AttachTo::Workspace(7)`; a missing, non-numeric or 0 value is an error.
  - Server `attach_to_a_named_workspace_shows_it`, in a new `tests/windows.rs` that Task 6 extends. Clients A and B attach. B detaches, then C connects with `AttachTo::Workspace(<B's view id>)`. C sees B's tabs, A still shows its own, and a later default launch does not get B's workspace.
- [x] **Step 2:** Run `cargo test -p jetty-server --test security --test windows` and `cargo test -p jetty-ui conn`.
  Expected: FAIL.
- [x] **Step 3:** Implement.
- [x] **Step 4:** Run `cargo test --workspace`. Expected: every existing server test still passes, now through the
  updated harness, with counts.
- [x] **Step 5:** Commit `feat(jetty-server): attach target in the handshake; clients send Attach`.

### Task 6: Server — move tabs between windows

**Files:** create `crates/jetty-server/src/router/windows.rs` (the pending drop and the move commands, as an
`impl Router` block); modify `router.rs`, `router/commands.rs`, `tests/common/mod.rs`, and `tests/windows.rs`.

**Interfaces:**
- Consumes: Task 1 moves; Task 4 messages.
- Produces (router-internal):
  ```rust
  const DROP_CLAIM_WINDOW: Duration = Duration::from_millis(300);
  struct PendingDrop { tab: jetty_core::TabId, from: WindowId, deadline: Instant }
  // Router gains `pending_drop: Option<PendingDrop>`.
  ```
- Rules:
  - `MoveTabToNewWindow { tab }` runs `move_tab_to_new_workspace(ws, tab)`. On `Some((new, fx))`: apply `fx`, then send `OpenWindow { workspace: new }` to the requester.
  - `DropTabOutside { tab }` is ignored unless `tab` is in the sender's workspace, and it replaces any pending drop.
    - With no other client, it resolves at once.
    - Otherwise it records `PendingDrop` and sends `TabDropOffered { tab }` to every other client.
  - `ClaimDroppedTab { tab, index }` counts only when a drop is pending for `tab`, the claimer is not `from`, the deadline has not passed, and `from` is still attached. It then runs `move_tab_to_workspace(src, tab, dst, index, now)` and clears the drop.
  - Expiry, or resolving at once, with no claim:
    - if the source still has at least 2 tabs, the `MoveTabToNewWindow` path runs and sends `OpenWindow` to `from`;
    - otherwise nothing happens.
  - `run` waits on `min(next_poll, pending.deadline)`.
  - `ClientGone(from)` (or `Detach`) clears a pending drop from that window.
- Test harness: `TestClient` records `pub opened: Vec<u64>` (from `OpenWindow`) and `pub offers: Vec<u64>` (from `TabDropOffered`).

- [x] **Step 1: Failing tests** in `tests/windows.rs` (state: `attach` from `common`, plus `NewTab` until the workspace
  view shows 2 tabs, as `new_tab_split_close_reflected_in_workspace_view` does):
  - `move_tab_to_new_window_sends_open_window`: A's view drops to 1 tab. `opened == [ws]`. A client connecting with `AttachTo::Workspace(ws)` sees the moved tab, and typing into it echoes (`wait_screen`).
  - `move_only_tab_to_new_window_is_refused`: no `OpenWindow`, and the view is unchanged after `drain_quiet`.
  - `claimed_drop_moves_the_tab_to_the_claiming_window`:
    - B gets `offers == [tab]`;
    - B sends `ClaimDroppedTab { tab, index: Some(0) }`, and the tab becomes B's first and active tab;
    - B's typing into its terminal echoes;
    - A's view no longer has it, and A gets no `OpenWindow`.
  - `claimed_drop_of_the_only_tab_closes_the_source_window`: A gets `WindowClosed`, and B has the tab.
  - `unclaimed_drop_opens_a_new_window`: B never claims, and A's `opened` gets one id (wait with `wait_until`, no sleep).
  - `drop_with_no_other_window_opens_a_new_window`: no other client exists, and A gets `OpenWindow`.
  - `unclaimed_drop_of_the_only_tab_does_nothing`: after `drain_quiet(600 ms)`, there is no `OpenWindow` and A still has its tab.
  - `second_claim_is_ignored`: B and C both claim. Exactly one of them ends up with the tab, and the other's tab count is unchanged.
  - `claim_from_the_source_window_is_ignored`.
  - `source_leaving_cancels_the_drop`: A drops, then disconnects. B's claim does nothing, and the tab stays in A's (detached) workspace.
  - `drop_of_a_tab_from_another_workspace_is_ignored`: A sends B's tab id, and nobody gets an offer.
  - `attach_to_a_shown_workspace_is_refused`: `WindowClosed`, then EOF.
- [x] **Step 2:** Run `cargo test -p jetty-server --test windows`. Expected: FAIL.
- [x] **Step 3:** Implement.
- [x] **Step 4:** Run `cargo test -p jetty-server`. Expected: all pass, with counts. Run `--test windows` 20 times in a
  loop; 0 failures (timing-sensitive file).
- [x] **Step 5:** Commit `feat(jetty-server): move tabs between windows (new window, claimed drop)`.

### Task 7: Server — the scratch terminal

**Files:** modify `crates/jetty-server/src/router.rs` (`refresh`), `router/commands.rs`, `view.rs`, and
`tests/common/mod.rs`; create `crates/jetty-server/tests/scratch.rs`.

**Interfaces:**
- Consumes: Task 2 `toggle_scratch`, `promote_scratch`, `Workspace::terminals`; Task 4 `ScratchView`.
- Rules:
  - In `refresh`, `c.terms = wk.terminals()`, so input, resize, scroll, mouse and selection reach the scratch.
  - The visible set is the active tab's terminals plus the scratch terminal while `shown`. A hidden scratch gets no pushes, and showing it pushes a full update (the existing newly-visible rule).
  - `ToggleScratch` uses as fallback cwd `io_cwd(focused terminal of the active tab)`, only when the model knows no folder for it (as `Split` does).
  - `PromoteScratch` maps straight to the model.
  - `workspace_view` fills `scratch` from `wk.scratch`.
- Test harness gains `pub fn scratch_of(ws: &WorkspaceView) -> Option<(u64, bool)>`.

- [x] **Step 1: Failing tests** in `tests/scratch.rs` (state: `attach`, plus `canonical_tempdir` and a `cd` typed into
  the first terminal, as `folder_from_the_os_names_tabs_and_is_inherited_and_recorded` builds it):
  - `toggle_scratch_starts_it_in_the_focused_terminals_folder`: the view's `scratch` is `Some((s, true))`, and typing `pwd` into `s` shows the temp dir.
  - `scratch_is_pushed_only_while_shown`:
    - hide it, type `echo hidden-$((40+2))` into it, and `drain_quiet`: no `TermUpdate` for `s` arrives;
    - show it: a full update containing `hidden-42` arrives.
  - `hidden_scratch_keeps_running_across_detach`: detach, then reattach. `scratch_of == Some((s, false))`, and toggling shows its earlier output.
  - `promote_scratch_makes_it_a_tab_and_next_toggle_starts_fresh`.
  - `scratch_exit_clears_it_from_the_view`: type `exit` into `s`; `scratch_of == None`, and the window stays open.
  - `scratch_terminal_is_owned_by_its_window_only`: a second client's `Input` to `s` is ignored.
- [x] **Step 2:** Run `cargo test -p jetty-server --test scratch`. Expected: FAIL.
- [x] **Step 3:** Implement.
- [x] **Step 4:** Run `cargo test -p jetty-server`. Expected: all pass, with counts.
- [x] **Step 5:** Commit `feat(jetty-server): scratch terminal toggle, visibility and promotion`.

### Task 8: Config — new actions

**Files:** modify `crates/jetty-config/src/keys.rs`.

**Interfaces (Produces):** new `Action` variants, appended to the `actions!` table in this order:

| Variant | Config name | Default chord |
|---|---|---|
| `CommandPalette` | `command_palette` | `ctrl+shift+p` |
| `ToggleScratch` | `toggle_scratch` | `f12` |
| `PromoteScratch` | `promote_scratch` | none |
| `MoveTabToNewWindow` | `move_tab_to_new_window` | none |
| `CloseWindow` | `close_window` | none |
| `QuitAll` | `quit_all` | none |

An action without a default chord can still be bound through `[keys]` (`bindings` already appends it).

- [x] **Step 1: Failing tests:**
  - `default_bindings_match_spec` gains the two chords; `Action::ALL.len() == 24`.
  - `override_replaces_and_conflicts_rejected` expects 20 default bindings.
  - New `unbound_actions_can_be_bound`: `move_tab_to_new_window = "ctrl+shift+l"` resolves, and `toggle_scratch = "ctrl+shift+t"` conflicts with `new_tab`.
- [x] **Step 2:** Run `cargo test -p jetty-config`. Expected: FAIL.
- [x] **Step 3:** Implement.
- [x] **Step 4:** Run `cargo test --workspace`. Expected: all pass. `jetty-ui`'s `run_action` ignores the new actions
  through its `_` arm until Tasks 9–11.
- [x] **Step 5:** Commit `feat(jetty-config): palette, scratch and window actions`.

### Task 9: UI — the command palette

**Files:** create `crates/jetty-ui/src/palette.rs`; modify `lib.rs`, `app.rs` (`Dialog::Palette`, a
`palette_sources` field), `app/commands.rs`, `menus.rs`, and `apps/client/src/main.rs` (`palette_sources: Vec::new()`).

**Interfaces (Produces):** the registration interface parallel plans use; the profiles plan registers a
`PaletteSource` from `apps/client`.
```rust
/// What choosing an entry does. A plan adding entries targets an existing Action/Command, or appends a variant here
/// and handles it in `ClientApp::run_palette_target`.
#[non_exhaustive] pub enum PaletteTarget { Action(Action), Command(Command) }  // Clone, Debug, PartialEq
pub struct PaletteEntry { pub label: String, pub keywords: String, pub shortcut: Option<String>, pub target: PaletteTarget }
/// What a source may consult, rebuilt each time the palette opens.
pub struct PaletteContext<'a> { pub settings: &'a Settings, pub bindings: &'a [(Chord, Action)] }
/// Contributes palette entries. Registered at the composition root (`AppOptions::palette_sources`); the built-in
/// action source is always first.
pub trait PaletteSource { fn entries(&self, cx: &PaletteContext<'_>, out: &mut Vec<PaletteEntry>); }
pub struct ActionSource;                                    // one entry per Action::ALL: label, keywords = name with '_'→' ', shortcut = chord_label
pub fn action_label(a: Action) -> &'static str;             // "New Tab", "Split Right", … "Command Palette", "Toggle Scratch Terminal", "Promote Scratch to Tab", "Move Tab to New Window", "Close Window", "Quit and End Everything"; `_ => a.name()`
pub fn score(query: &str, haystack: &str) -> Option<i32>;   // None = no match
pub struct Palette { /* query, entries, matches: Vec<usize>, selected */ }
impl Palette {
    pub fn new(entries: Vec<PaletteEntry>) -> Self;
    pub fn set_query(&mut self, q: &str);                   // re-rank, selection back to 0
    pub fn move_selection(&mut self, delta: isize);         // clamps to 0..matches.len()
    pub fn chosen(&self) -> Option<&PaletteEntry>;
    pub fn visible(&self) -> impl Iterator<Item = (usize, &PaletteEntry)>;
}
pub enum PaletteOutcome { Open, Close, Run(PaletteTarget) }
pub fn show(ctx: &egui::Context, p: &mut Palette, toggle_chord: Option<&Chord>) -> PaletteOutcome;
// app.rs
pub struct AppOptions { /* … */ pub palette_sources: Vec<Box<dyn PaletteSource>> }
// menus.rs: Command::OpenPalette; View menu item "Command Palette…" (Action::CommandPalette)
```

**Scoring** (the tests do not pin this down, so it is specified here):
- Normalize the query: lowercase, `_` → space, spaces removed. An empty query matches everything with score 0, in
  registration order.
- The haystack is `label + " " + keywords`, lowercased. Every query char must appear in order, else `None`. A query
  longer than the haystack is `None` at once.
- Best alignment by DP over (query char, haystack char), in chars, not bytes. Each match earns:
  - +16 at a word start (index 0, or after a space or punctuation);
  - +8 extra on the very first haystack char;
  - +8 when it directly follows the previous match;
  - +1 otherwise;
  - −1 for each haystack char skipped between two matches.
- Rank by score descending, then shorter label, then registration order.

**Widget:**
- A `Modal` 560 pt wide (at most 90% of the window): a single-line text field with focus, then up to 12 rows. Each row shows the label on the left and the shortcut, weak, on the right; the selected row is highlighted.
- Keys are consumed before the text field sees them:
  - ArrowUp/Down and PageUp/Down move the selection;
  - Enter runs the selection (nothing with no match);
  - Escape or the palette chord closes it.
- Mouse: hovering a row selects it, clicking runs it, and a backdrop click closes the palette.
- The palette closes before its target runs, so a target that opens a dialog (`QuitAll`) shows that dialog. While it is
  open, nothing reaches a terminal (the existing `dialog.is_some()` gate).
- `run_action` maps:
  - `CommandPalette` → open the palette, building entries from `ActionSource` then each registered source;
  - `CloseWindow` → `Command::CloseWindow`;
  - `QuitAll` → `Command::QuitAll`.

- [x] **Step 1: Failing tests** (pure, in `palette.rs`):
  - `action_entries_list_every_action_with_its_shortcut`: the count equals `Action::ALL.len()`. NewTab → "Ctrl+Shift+T", ToggleScratch → "F12", MoveTabToNewWindow → `None`.
  - `action_labels_cover_every_action`: for each action, `action_label(a) != a.name()` and the label is non-empty.
  - `empty_query_lists_everything_in_order`.
  - `word_starts_beat_scattered_letters`: "sr" ranks Split Right above Scroll Page Up.
  - `prefix_beats_inner_match`: "pa" ranks Paste above Command Palette.
  - `keywords_match_config_names`: "split_right" and "scratch" each find their action first.
  - `query_is_case_insensitive`.
  - `no_match_chooses_nothing`: "xyzzy" leaves `matches` empty and `chosen()` `None`.
  - `selection_moves_clamps_and_resets_on_new_query`.
  - `odd_queries_do_not_panic`: "é", "日本", "   ", a 10,000-char query, and "\u{0}".
  - `registered_sources_follow_the_actions`: a test `PaletteSource` adding "Profile: fish" puts it after every action entry, and it is found by "fish".
- [x] **Step 2:** Run `cargo test -p jetty-ui palette`. Expected: FAIL.
- [x] **Step 3:** Implement `palette.rs`, the app glue and the menu item.
- [x] **Step 4:** Run `cargo test --workspace`. Expected: all pass, with counts.
- [x] **Step 5: GUI check:** `jetty --debug-action command_palette --screenshot "$TMPDIR/palette.png" 1500` shows
  the palette with shortcuts. Read the PNG.
- [x] **Step 6:** Commit `feat(jetty-ui): command palette with registrable sources`.

### Task 10: UI — the drop-down scratch terminal

**Files:**
- Create `crates/jetty-ui/src/scratch.rs` (pure geometry and focus) and `crates/jetty-ui/src/app/scratch.rs` (drawing, edge drag, save).
- Modify `lib.rs`, `app.rs`, `app/view.rs`, `app/pointer.rs`, `app/commands.rs`, `app/session.rs` and `menus.rs`.
- Modify `apps/client/Cargo.toml` (add `jetty-core`, `jetty-persist`) and `apps/client/src/main.rs`: load `JsonClientStateStore::new(&jetty_platform::state_dir())` before eframe starts, falling back to the default with a warning.

**Interfaces:**
- Consumes: Task 3 `ClientState`, `ClientStateStore`; Task 4 `ScratchView`, `ToggleScratch`, `PromoteScratch`; Task 8 actions.
- Produces:
  ```rust
  // scratch.rs
  pub fn scratch_rect(area: egui::Rect, fraction: f32, cell_h_pt: f32) -> egui::Rect; // top-anchored, full width; height = clamp(fraction)·area.h, ≥ 2 rows + pane padding, ≤ area.h
  pub fn fraction_at(area: egui::Rect, pointer_y: f32) -> f32;                        // (y − top)/h, clamped to MIN..=MAX
  pub fn key_target(focused: Option<TerminalId>, scratch: Option<&ScratchView>, scratch_focus: bool) -> Option<TerminalId>;
  // app.rs
  pub struct AppOptions { /* … */ pub client_state: ClientState, pub client_state_store: Arc<dyn ClientStateStore + Send + Sync> }
  // menus.rs: Command::{ToggleScratch, PromoteScratch}; View menu "Scratch Terminal" (Action::ToggleScratch);
  // pub fn scratch_menu(ui, term, has_selection) -> Option<Command>: Copy, Paste, separator, "Promote to Tab", "Hide"
  ```
- Rules:
  - **Geometry:** while the scratch is shown, it is appended last to `geom.panes`, so resize, render preparation and the paint callback treat it as a pane. Geometry also records `scratch: Option<egui::Rect>`.
  - **Hit-testing:** `pane_at` searches from the end, so the topmost wins. `separator_at` ignores points inside the scratch rect. The scratch's `ui.interact` is registered after the panes'.
  - **Drawing:** an opaque background-colour fill, then the grid. A 4 pt bottom edge shows the vertical resize cursor; dragging it sets the height live, and on release the new `ClientState` is saved on a short-lived thread named `jetty-save-state`.
  - **Visibility and focus:**
    - On a view where `scratch.shown` turns true, set `scratch_focus = true`; when it turns false or the scratch is gone, set it to false.
    - Clicking a pane sets it false; clicking the scratch sets it true.
    - Every keyboard path that used `self.focused` (typing, paste, copy, select all, page scroll, close pane) uses `key_target`.
    - Focus movement (Alt+arrows) does nothing while the scratch has focus.
  - **Session:** `set_workspace`'s `live` set includes the scratch terminal, so its `TermView` survives views.
  - **Actions:** `ToggleScratch` sends `ToggleScratch`. `PromoteScratch` sends `PromoteScratch` when a scratch exists.

- [x] **Step 1: Failing tests** (pure, `scratch.rs`):
  - `scratch_rect_is_top_anchored_and_clamped`: area 0,40 to 800×600 at 0.4 gives the top 240 pt; 0.05 is clamped to 0.15 and 1.0 to 0.90.
  - `tiny_window_keeps_two_rows`: area height 30 pt with 16 pt cells gives height ≥ 32 pt capped at the area (never beyond it).
  - `drag_maps_pointer_to_fraction_and_clamps`: pointer above the area gives 0.15, below gives 0.90, NaN gives 0.40.
  - `key_target_follows_scratch`:
    - shown with focus gives the scratch;
    - shown without focus gives the pane;
    - hidden gives the pane even if the stale flag is set;
    - no scratch gives the pane;
    - no pane and no scratch gives `None`.
- [x] **Step 2:** Run `cargo test -p jetty-ui scratch`. Expected: FAIL.
- [x] **Step 3:** Implement the pure module, then the app glue, menus and the client wiring.
- [x] **Step 4:** Run `cargo test --workspace`. Expected: all pass, with counts.
- [x] **Step 5: GUI check (X11 and Wayland):** Run by the owner on KWin Wayland, 2026-12-06 (sandboxed runtime and state dirs, release build 810e501): every by-hand check passed.
  - `jetty --debug-action toggle_scratch --screenshot "$TMPDIR/scratch.png" 2000` shows the scratch over the top 40% with the tab bar visible. Read the PNG.
  - By hand:
    - type into the scratch, press F12 twice, and the text is still there;
    - drag the edge, restart `jetty`, and the height is remembered;
    - "Promote to Tab" adds a tab, and F12 then starts a fresh shell;
    - close the window, relaunch, and the hidden scratch is still running.
- [x] **Step 6:** Commit `feat(jetty-ui): drop-down scratch terminal`.

### Task 11: UI — open, drag out and drop tabs across windows

**Files:**
- Create `crates/jetty-ui/src/tab_drag.rs` (pure: release classification, the drop-offer state machine, insert index) and `crates/jetty-ui/src/app/windows.rs` (the `OpenWindow` launch with activation token, drag-out detection, claims).
- Modify:
  - `tabs.rs`: the payload becomes `TabDrag { index: usize, tab: TabId }`, and `tab_bar` returns `TabBarResponse { picked: Option<Command>, tab_rects: Vec<egui::Rect> }`;
  - `menus.rs`: a Window menu with "Move Tab to New Window" and "Promote Scratch to Tab"; the tab menu gains "Move to New Window" (disabled when `tab_count == 1`); `Command::MoveTabToNewWindow(usize)`;
  - `app.rs`, `app/session.rs`, `app/view.rs`, `app/commands.rs`, `lib.rs`;
  - `apps/client/src/main.rs`: the `OpenWindow` implementation.

**Interfaces:**
- Consumes: Task 4 messages; Task 5 `--attach-workspace`; Task 8 `MoveTabToNewWindow`.
- Produces:
  ```rust
  // app.rs
  /// Opens a window on `workspace` as a new client process.
  pub struct WindowLaunch { pub workspace: WorkspaceId, pub activation_token: Option<String> }
  pub type OpenWindow = Arc<dyn Fn(WindowLaunch) -> io::Result<()> + Send + Sync>;
  // app/windows.rs: const TOKEN_WAIT: Duration = Duration::from_millis(300);
  pub struct AppOptions { /* … */ pub open_window: OpenWindow }
  // tab_drag.rs
  pub const OFFER_TTL: Duration = Duration::from_millis(250);
  pub const ENTER_SLACK: Duration = Duration::from_millis(500);
  pub enum Release { Reorder, Outside, Cancel }
  pub fn classify_release(pos: Option<egui::Pos2>, window: egui::Rect, tab_bar: egui::Rect) -> Release; // None (pointer gone) → Outside
  pub struct DropOffers { /* offer: Option<(TabId, Instant)>, entered_at: Option<Instant>, was_inside: bool */ }
  impl DropOffers {
      pub fn on_offer(&mut self, tab: TabId, now: Instant);
      pub fn on_pointer(&mut self, inside: bool, buttons_down: bool, now: Instant); // records the outside→inside edge with no button down
      pub fn claim(&mut self, now: Instant) -> Option<TabId>;                      // entered within ENTER_SLACK before the offer or during OFFER_TTL; returns once
  }
  pub fn insert_index(tab_rects: &[egui::Rect], pos: egui::Pos2) -> Option<usize>;
  ```
- **apps/client `open_window`:**
  - It spawns `current_exe() --attach-workspace <id>` with stdin set to null.
  - With a token, it sets both `XDG_ACTIVATION_TOKEN` and `DESKTOP_STARTUP_ID` to it; with none, it removes both.
  - A detached thread `wait`s on the child, so the child never lingers as a zombie.
- **Flow:**
  - `ServerMsg::OpenWindow { workspace }` queues a launch and calls `frame.request_activation_token()`.
  - `logic` launches when `take_activation_token()` yields a token, or after `TOKEN_WAIT` with none, and repaints every 50 ms while it waits.
  - A failed launch shows the notice "Could not open a new window: {e}. The tab is in a detached workspace; launching Jetty opens it."
- **Drag-out:**
  - In the frame where a `TabDrag` payload is present and the pointer is released, `classify_release` decides. `Outside` sends `DropTabOutside { tab }`; `Cancel` does nothing.
  - Reorder stays egui's existing `dnd_release_payload`.
- **Claim:**
  - `TabDropOffered` calls `on_offer`. Every `logic` pass feeds `on_pointer` from `latest_pos` inside `content_rect` and from `any_down`.
  - A `claim` result sends `ClaimDroppedTab { tab, index: insert_index(tab_rects, pos) }`, and the window requests focus (`ViewportCommand::Focus`; compositors may refuse).
- **Actions and menus:** `MoveTabToNewWindow` resolves the active tab's id and sends it, only when the workspace has more than one tab.

- [x] **Step 1: Failing tests** (pure, `tab_drag.rs`; time comes in as `Instant` arguments, no sleeps):
  - `release_outside_the_window_is_a_drag_out`.
  - `release_on_the_tab_bar_is_a_reorder`.
  - `release_inside_off_the_bar_cancels`.
  - `pointer_gone_while_dragging_counts_as_outside`.
  - `offer_is_claimed_when_the_pointer_entered_just_before`: entered at t, offer at t+100 ms, claim gives `Some`.
  - `offer_is_claimed_when_the_pointer_enters_soon_after`: offer at t, entered at t+100 ms.
  - `stale_enter_does_not_claim`: entered at t, offer at t+900 ms.
  - `pressed_buttons_block_a_claim`.
  - `offer_expires`: entered at t+300 ms after an offer at t.
  - `claims_once`.
  - `insert_index_from_tab_rects`: left half of tab 2 gives `Some(2)`, right half gives `Some(3)`, below the bar gives `None`.
  - `open_window_failure_shows_a_notice`: logic-level, with an `OpenWindow` that returns an error. Factor the launch step into `fn launch(open: &OpenWindow, l: WindowLaunch) -> Option<String>` (the notice text) and test that.
- [x] **Step 2:** Run `cargo test -p jetty-ui tab_drag`. Expected: FAIL.
- [x] **Step 3:** Implement the pure module, then the app glue, menus and `open_window`.
- [x] **Step 4:** Run `cargo test --workspace`. Expected: all pass, with counts.
- [x] **Step 5: GUI check (KWin Wayland, plus X11; GNOME if available):** Run by the owner on KWin Wayland, 2026-12-06 (sandboxed runtime and state dirs, release build 810e501): every by-hand check passed. X11 was covered by the scripted isolated runs; GNOME was not run. Drop timing, release to claim: 8.2, 6.5, 6.0 and 8.9 ms across four claimed drops (the target's pointer-enter precedes the offer), so `DROP_CLAIM_WINDOW` 300 ms, `OFFER_TTL` 250 ms and `ENTER_SLACK` 500 ms are kept unchanged.
  - With `JETTY_LOG=debug`, log the event sequence of a release outside the window (positions, `PointerGone`) and the delay until the other window sees the pointer.
  - Adjust the timing constants if the delay exceeds `ENTER_SLACK`, and record the numbers in this plan.
  - By hand:
    - drag a tab to the desktop, and a new focused window shows it;
    - drag one onto another window's tab bar, and it lands at that position;
    - drag the only tab onto another window, and the source closes;
    - drag the only tab to the desktop, and nothing happens;
    - "Move Tab to New Window" works from the menu and from the palette.
- [x] **Step 6:** Commit `feat(jetty-ui): open, drag out and drop tabs across windows`.

### Task 12: Closing — ADR, spec notes, gates, tracker

**Files:** create `docs/adr/NNNN-one-client-process-per-window.md` (next free number at merge); modify
`docs/superpowers/specs/2026-12-04-agent-terminal-design.md` and this plan.

- [x] **Step 1:** Rebase onto `main` (`scripts/land.sh` does it at landing; do it now to test). Look for parallel plans
  that touched the ⚠ files. Re-read each file both sides changed, renumber `PROTO_VERSION` if needed, and regenerate the
  golden bytes.
- [x] **Step 2:** Write the ADR (template `0000-template.md`).
  - Context: §5 and §7.1 of the spec, and decision 1's evidence.
  - Decision: one process per window; the `Attach` handshake; the drop claim through the server, with its constants.
  - Alternatives: egui multi-viewport in one process; geometric hit-testing.
  - Consequences: memory per window (with the Step 4 numbers); the tray and Overview need their own owner process.
- [x] **Step 3:** Amend the parent spec, only after the owner confirmed decisions 1 and 5:
  - §5 diagram caption: "GUI client (one process per window)";
  - §5.1 Tab and Terminal rows: "floating terminals" → "scratch terminal (one per window)";
  - §7.1: "Floating panes over the terminal" → "a drop-down scratch terminal per window (issue #17)".
- [x] **Step 4:** Gates:
  - `bash scripts/check.sh`: report the passed and failed counts.
  - Memory: RSS of one idle window and of two windows, from `ps -o rss`; each client stays under 100 MB.
  - Latency: `scripts/perf-latency.sh` with a Jetty preset, or NOT MEASURED citing #3.
  - Idle CPU: about 0% for 30 s with a hidden scratch and two windows.
- [ ] **Step 5:** Tracker: comment on #17 with what shipped and close it. File issues for what this plan deferred:
  - per-tab floating layers (owner: "may come later");
  - scratch slide animation (if decision 5 stands);
  - "New Window" and the window-mode setting (git and workspaces plan);
  - window placement on X11.
- [x] **Step 6:** Write the rulings ledger into this plan.
- [ ] **Step 7:** Commit `docs: ADR one client process per window; spec notes for the scratch terminal`. Land with
  `scripts/land.sh`.

## Rulings and deviations

Branch `plan/v1-windows-scratch-palette`, based on `main` 4aa537f (no rebase needed: `main` has not moved). `PROTO_VERSION` is 3. ADR: `docs/adr/0014-one-client-process-per-window.md`.

### Rulings

| # | Ruling | Why | Cost if wrong |
|---|---|---|---|
| R1 | `attach_to_a_shown_workspace_is_refused` is written in Task 5, not Task 6. | The router rule lands in Task 5; a check must fail once before it is trusted. | None; the test moved one task earlier. |
| R2 | Task 12 Step 3 only checked the spec amendments made in 4aa537f (§5 diagram, §5.1, §7.1), and added "issue #17" to §7.1. | The plan header says Task 12 only checks them. | A wording tweak. |
| R3 | Task 3 extracted the inline atomic write of `JsonStore::save` into `atomic::write_atomic` (behaviour unchanged). | The plan says "moved", but the code was inline. | None. |
| R4 | Dragging a window's only tab into another window retires the source workspace and ends its scratch (killed, recorded in Recently closed). | Same as closing the last tab (decision 5). | A hidden scratch shell ends on that drag; its session can be reopened. |
| R5 | A `DropTabOutside` that replaces another window's pending drop drops the old one silently: the old source keeps its tab and no window opens. | The brief says "replaces any pending drop"; one user cannot release two drags within 300 ms. | In a near-impossible race a drag-out opens no window; the tab is never lost. |
| R6 | Every GUI check runs isolated (temporary `XDG_*` dirs, absolute `WAYLAND_DISPLAY`, this branch's binaries). | The owner's live server is on the default socket and this branch speaks protocol 3. | None. |
| R7 | Typing "scratch" in the palette ranks Promote Scratch to Tab above Toggle Scratch Terminal. | The plan's scoring is explicit (equal score, shorter label wins); "toggle_scratch" finds Toggle first. | "scratch" + Enter promotes (a no-op with no scratch) instead of toggling. |
| R8 | `tiny_window_keeps_two_rows` is split into a 200 pt case and a 30 pt case; in the 30 pt area the cap wins. | The plan text contradicts itself (at least 32 pt in a 30 pt area); "never beyond it" is explicit. | None. |
| R9 | `tab_bar` takes a caller-owned `&mut Vec<egui::Rect>` (cleared and refilled, capacity kept); `TabBarResponse` has no `tab_rects`. | Standards §1.4 (no per-frame allocation) binds; the plan's interface is only an argument. | One signature differs from the plan; the agent-subsystem plan, which also edits `tabs.rs`, rebases onto it. |
| R10 | The final-review fix wave covers the palette chord, the saved scratch record on a retiring move, the busy-scratch confirmation, the ADR and plan text, the orphan server, unique temp names, the security bound, the last-variant golden bytes, the standards text and the two ownership tests. The review's other minors become issues. | The final reviewer's triage. | Small polish items wait for issues. |
| R11 | (Resolved) `scripts/land.sh` did not run until the owner has done Task 10 and Task 11 Step 5 by hand on KWin Wayland. | The plan makes those checks part of the tasks; isolated Wayland runs hang here; protocol 3 is costly to back out once parallel plans rebase onto it. | Resolved: the owner's pass happened before landing. |
| R12 | An only tab dropped on another window moves there and the source window closes; D2's "a drag-out of its only tab does nothing" holds only for a release over no Jetty window. | D2's sentence and Task 6's `claimed_drop_of_the_only_tab_closes_the_source_window` disagree inside the plan; the code and ADR 0014 follow Task 6. | If D2 was meant literally, the router refuses that claim and the Task 6 test inverts. |
| R13 | New Window lands on this branch: Ctrl+Shift+N, the File menu and the palette open a new client process on a new, empty workspace through the appended `AttachTo::NewWorkspace { cwd_from }` (protocol stays 3: nothing has landed) and the hidden `--new-workspace [--cwd-from ID]`. Move Tab to New Window with one tab shows a notice instead of doing nothing. | The owner asked for it while testing by hand (Move Tab to New Window did nothing with one tab, and no other way opened a window); the plan had deferred New Window to the git/workspaces plan. | The semantics differ from what the owner wants; the owner can redirect. |

### Deviations from the plan's text

- Task 5 added a handshake deadline over the whole `Attach` handshake (a drip-fed `Attach` is dropped at the deadline) and the test `attach_dripped_past_the_deadline_is_dropped`.
- Task 3 put the shared `io_err` and quarantine helpers in `atomic.rs` as well.
- Task 6 changed the test client so it ignores a `Pace` write error after the server closes (the refused-attach test flaked 4/40 with `BrokenPipe`).
- Task 9 added `visible_shows_at_most_twelve_rows_around_the_selection` and made `chord_matches` `pub(crate)`.
- Task 10 made the menus' Close Pane, Paste and Select All follow the key target, added `scratch_focus_follows_visibility`, and keeps scratch focus client-only (no `Focus` message).
- Task 11 cancels a recorded pointer entry when a button is pressed inside the window, and a drop past a row's end or in a gap inserts after that row's last tab.
- R13 added New Window (`Action::NewWindow`, `AttachTo::NewWorkspace`, `Model::attach_window_to_new`, `WindowTarget` in `WindowLaunch`), which the plan left to a later plan, and the one-tab notice "This window has only one tab.".

### Gate results

- `bash scripts/check.sh` at the Task 12 head: fmt ok, clippy ok, `cargo test --workspace` Passed 496, Failed 0 (5 ignored), `cargo deny check` ok. The first run failed once on the known flake `jetty-server socket::tests::stale_socket_is_replaced` (`socket.rs` is untouched by this branch); the rerun passed.
- Memory, RSS from `ps -o rss` (KiB), release build, X11, 960x600 window, isolated dirs, one idle shell plus a hidden scratch terminal per window: one window 96,816 KiB (94.5 MiB); two windows 96,916 and 96,876 KiB; server 5,764 KiB. Against the performance plan's gate (client RSS under 100,000,000 bytes) the margin is about 0.9 MB for one window and 0.8 MB for two. A debug build measures about 126,000 KiB per client.
- Plan A's 93,004 KiB (90.8 MiB) was on Wayland with one idle `sleep` shell at 103x28 (`scripts/bench-idle-mem.sh`). The same-unit difference is 3,812 KiB for one window, and the two-window clients are 3,912 and 3,872 KiB above Plan A's 93,004 KiB; the figures are confounded by backend, window size and the extra terminal: it is not a growth figure.
- Idle CPU over 30 s: client 0-2 ticks (0.0-0.1%), server 0 ticks, for one and for two windows.
- Latency: NOT MEASURED. `latency-probe` has presets `alacritty` and `spike` only, no Jetty preset (issue #3).

### NOT RUN / NOT MEASURED

- Wayland GUI checks: RUN by the owner (Task 10 and Task 11 Step 5, all passed). The isolated `--screenshot` capture on Wayland still hangs here, with this branch's binary and with the released one (environmental).
- Latency: NOT MEASURED (issue #3, no Jetty preset in `latency-probe`).
- Drop timing: measured (Task 11 Step 5); the constants are unchanged. `TOKEN_WAIT` was not separately measured.
- Frame rate with several vsynced windows, and the start time of a new window process: NOT MEASURED.
- Memory growth from this plan. Owner follow-up: run `scripts/bench-idle-mem.sh` at 4aa537f and at the branch head in the Wayland session, with and without a scratch terminal.

### Questions for the owner

1. R5: a replaced pending drop is dropped silently (the old tab stays, no window). Acceptable?
2. R7: should "scratch" rank Toggle Scratch Terminal first (needs a different tie-break than the plan's)?
3. New Tab's folder and the window title follow the pane while the scratch has the keyboard. Should they follow the tab's pane instead?
4. R4: dropping a window's only tab on another window ends the source's scratch terminal without asking, even when it is busy (a drag cannot ask mid-drag). Options: keep the kill; refuse the claim while the source's scratch is busy (the tab stays); promote the scratch into the destination as a tab.
