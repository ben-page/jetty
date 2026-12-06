# V1 Plan A — Usable Slice Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The first production terminal: a background server that owns the terminals, plus a single-window egui client with tabs, splits, scrollback, selection, detach/reattach, menus and settings. It must be correct, and no slower than the v0 spike.

**Architecture:** `jetty-core` is pure. It holds the model, the layout tree, the lifecycle rules and the push pacer.

On the server side:
- **Adapters:** `jetty-term` (emulation), `jetty-pty` (one reader/parser thread and one writer thread per terminal), `jetty-persist` and `jetty-platform`.
- **`jetty-server`** orchestrates them:
  - one router thread owns the model;
  - one session thread per client does pacing, encoding and writing;
  - one reader thread per client.

On the client side: `jetty-ui` (egui chrome), `jetty-render` (wgpu grid) and `jetty-config`. The binaries in `apps/*` are composition roots only.

**Tech Stack:**
- Rust 1.100, edition 2024
- alacritty_terminal 0.26, portable-pty 0.9, interprocess 2.4 (file-path sockets), crossbeam-channel 0.5, parking_lot 0.12
- serde 1, postcard 1 (`use-std`)
- eframe/egui/egui-wgpu 0.38 (use `eframe::wgpu`), cosmic-text 0.19, bytemuck 1
- toml 0.9, notify 8, thiserror 2, anyhow 1 (apps and tests only), tracing 0.1, tracing-subscriber 0.3
- insta 1, criterion 0.8 (dev)

**Spec:** `docs/superpowers/specs/2026-12-05-v1-slice-design.md` (parent: `2026-12-04-jetty-design.md`). Also binding: `docs/engineering/standards.md`, ADR-0001…0009, `docs/superpowers/spike/2026-12-v0-results.md`.

## Global Constraints

- **Standards in full:**
  - layering: `jetty-core` has no I/O, threads, OS, GUI or serde;
  - typed errors per crate (`thiserror`); `anyhow` only in `apps/*` and tests;
  - no `unwrap`/`expect` outside tests except documented invariants;
  - `#![forbid(unsafe_code)]` everywhere except `jetty-platform`, where each `unsafe` gets a `// SAFETY:` comment;
  - rustdoc on public items;
  - `scripts/check.sh` (fmt, clippy `-D warnings`, test, `cargo deny check`) passes before every commit;
  - Conventional Commits scoped by crate (e.g. `feat(jetty-core): …`).
- **Vocabulary (ADR-0006):** `Window`, `Workspace`, `Tab`, `Terminal`, `Session` in type names and UI text.
- **Names:**
  - app id constant `APP_ID = "jetty"`;
  - binaries `jetty-server`, `jetty`;
  - socket `$XDG_RUNTIME_DIR/jetty/server.sock` (directory mode 0700);
  - config `$XDG_CONFIG_HOME/jetty/config.toml`;
  - state `$XDG_STATE_HOME/jetty/`, falling back to `~/.local/state/jetty/`.
- **Security (standards §1.5):** peer euid is checked on both sides; the handshake has a 2 s timeout off the accept loop; every peer-supplied size is capped (`MAX_DIM = 1000` columns and rows, 64 MiB frame, 1 MiB `Input`, 10 MiB paste).
- **Hot path (standards §1.4):**
  - one reader/parser thread per terminal: it parses after each read (taking the lock per read) and reads again while data is ready (`poll`, no `O_NONBLOCK`), up to 1 MiB per batch; one damage signal per batch (ADR-0011 amendment, R52);
  - PTY input is written only by that terminal's writer thread;
  - no channel send per PTY read: damage is signalled through a coalescing `bounded(1)` `try_send`;
  - row encoding happens outside the terminal lock.
- **Pacer constants:** `MAX_IN_FLIGHT = 2`; minimum interval `max(1000/refresh_hz, ema(draw_ms))` ms, with `refresh_hz` defaulting to 60 and the EMA alpha 0.2. **An idle terminal's echo is pushed immediately** (no timer wait when the interval since the last push has already elapsed).
- **Defaults:**
  - scrollback 10,000 lines;
  - tab style `wrap`;
  - emoji font `Noto Color Emoji`;
  - font: system monospace at 14 px;
  - Recently closed keeps 50 entries.
- **Shortcuts:**
  - Ctrl+Shift+T new tab, Ctrl+Shift+W close pane;
  - Alt+Shift+Right split right, Alt+Shift+Down split down;
  - Alt+Arrow focus pane;
  - Ctrl+Tab / Ctrl+Shift+Tab switch tab;
  - Ctrl+Shift+C / Ctrl+Shift+V copy and paste;
  - Shift+PgUp/PgDn scroll;
  - Ctrl+Plus / Ctrl+Minus / Ctrl+0 font size.
  - **Never bind bare Ctrl+letter.**
- **Launch rule:** a client attaches to the most recently detached workspace, otherwise it creates `workspace-N`. A workspace is shown in at most one window.
- **Persistence:** only Recently closed (session records). No layout persistence.
- **Merge gate (Plan A):** functionally complete, all tests green, and **no slower than the v0 spike** on interleaved `cat` 100 MB and the vtebench subset (`scrolling`, `scrolling_fullscreen`, `dense_cells`). Idle CPU about 0%. Client under 100 MB idle, server under 10 MB base. Latency is a follow-up until `plan/latency-probe` merges.
- **Root `Cargo.toml`:** `members = ["crates/*", "apps/*", "tools/*"]`, `exclude = ["spike"]`. `plan/latency-probe` also creates this file; the second plan to merge resolves the conflict by taking the union of members. ADR numbers: this plan's two ADRs take the next free numbers at merge time (0010 is the project name).

## Review Focus

1. **Full-screen apps that switch terminal modes** (vim, less, htop) need app-cursor keys, the alternate screen, bracketed paste and mouse reporting to work. A reasonable person expects arrows in vim and mouse in htop to behave → Task 5 test `modes_are_reported_in_update`; Task 11 tests `arrows_use_ss3_in_app_cursor_mode` and `paste_is_bracketed_when_enabled`; Task 10 test `mouse_event_encoded_sgr_when_reporting`.
2. **A program sets a hostile or huge title, or a malformed OSC 7** (an untrusted remote host over ssh). Titles are capped at 256 chars with control characters stripped; OSC 7 is only accepted as a `file://` URL whose path decodes, otherwise ignored → Task 5 tests `title_is_sanitized_and_capped` and `osc7_rejects_non_file_urls`.
3. **Two windows race for the same detached workspace** (two launches in quick succession). Each must get a distinct workspace → Task 3 test `two_attaches_never_share_a_workspace`.
4. **Paste of a huge clipboard (MiBs) into a busy shell.** No deadlock, the UI doesn't freeze, and input over 10 MiB is refused with a message → Task 9 test `large_paste_does_not_block_router` and Task 11 test `oversized_paste_is_refused`.
5. **Server crashes or is killed while a client is open.** The client shows "server stopped" with a Restart button instead of hanging or crashing → Task 13 test `client_reports_server_gone` (logic level, connection state machine).

---

## File structure (new)

```
Cargo.toml  rust-toolchain.toml  scripts/check.sh  deny.toml (exists)
crates/jetty-core/src/{lib.rs,ids.rs,layout.rs,model.rs,lifecycle.rs,pacer.rs,session.rs,ports.rs}
crates/jetty-protocol/src/{lib.rs,messages.rs,framing.rs,row.rs,caps.rs}
crates/jetty-term/src/{lib.rs,term.rs,osc.rs,encode.rs,modes.rs}
crates/jetty-pty/src/{lib.rs,io.rs,spawn.rs}
crates/jetty-persist/src/{lib.rs,store.rs}
crates/jetty-platform/src/{lib.rs,paths.rs,socket.rs,proc.rs}
crates/jetty-server/src/{lib.rs,router.rs,client.rs,listener.rs,error.rs}  crates/jetty-server/tests/*.rs
crates/jetty-config/src/{lib.rs,settings.rs,watch.rs,keys.rs}
crates/jetty-render/src/{lib.rs,atlas.rs,boxdraw.rs,grid.rs,pipeline.rs,shader.wgsl}
crates/jetty-ui/src/{lib.rs,conn.rs,input.rs,shortcuts.rs,tabs.rs,panes.rs,selection.rs,menus.rs,app.rs}
apps/server/src/main.rs  apps/client/src/main.rs
docs/adr/NNNN-server-threading-no-async-runtime.md  docs/adr/NNNN-feedback-tuned-push-protocol.md (next free numbers at merge)
```

---

### Task 1: Workspace scaffold, checks, core ids

**Files:**
- Create the root `Cargo.toml` with `[workspace.package]` (edition, license, `rust-version = "1.100"`), `[workspace.dependencies]` (all from the Tech Stack) and `[workspace.lints]` (standards §2: `clippy::pedantic` warn with a commented allow list, `unwrap_used`/`expect_used` warn, `missing_docs` warn, `unsafe_code` forbid).
- Create `rust-toolchain.toml` (`channel = "1.100"`, components rustfmt, clippy).
- Create `scripts/check.sh` (`cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && cargo deny check`).
- Create `crates/jetty-core/{Cargo.toml,src/lib.rs,src/ids.rs}`.

**Interfaces (Produces):**
```rust
// jetty-core::ids — newtypes, Copy + Eq + Hash + Ord + Debug
pub struct WindowId(u64); pub struct WorkspaceId(u64); pub struct TabId(u64); pub struct TerminalId(u64); pub struct SessionId(u64);
pub struct IdGen { next: u64 } impl IdGen { pub fn new() -> Self; pub fn next<T: From<u64>>(&mut self) -> T; } // ids are never reused
```

- [x] **Step 1:** Install `cargo-deny` (`cargo install --locked cargo-deny`) if it's missing. Write the root files and the jetty-core crate with `#![forbid(unsafe_code)]` and the module doc ("pure domain; must not depend on I/O, threads, OS, GUI or serde").
- [x] **Step 2: Failing tests** in `ids.rs`:
  - `ids_are_unique_and_increasing`: three calls give 1, 2, 3.
  - `distinct_id_types_do_not_mix`: a compile-level check via typed functions; one `WindowId` and one `TabId` from the same generator are distinct values.
- [x] **Step 3:** Implement it.
- [x] **Step 4:** `scripts/check.sh` is green (`cargo deny check` must pass on this dependency set; fix `deny.toml` exceptions only with a reason comment).
- [x] **Step 5:** Commit `chore: root workspace, toolchain, checks; feat(jetty-core): ids`.

---

### Task 2: Layout tree (splits)

**Files:** create `crates/jetty-core/src/layout.rs`.

**Interfaces (Produces):**
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum SplitDir { Right, Down }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum FocusDir { Left, Right, Up, Down }
#[derive(Clone, Copy, Debug, PartialEq)] pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
pub enum Layout { Leaf(TerminalId), Split { dir: SplitDir, ratio: f32, a: Box<Layout>, b: Box<Layout> } }
impl Layout {
  pub fn leaf(t: TerminalId) -> Self;
  pub fn split(&mut self, target: TerminalId, dir: SplitDir, new: TerminalId) -> bool; // ratio 0.5; new goes right/below
  pub fn remove(&mut self, target: TerminalId) -> Removal; // collapses parent
  pub fn terminals(&self) -> Vec<TerminalId>;              // reading order
  pub fn rects(&self, area: Rect) -> Vec<(TerminalId, Rect)>;
  pub fn set_ratio_at(&mut self, a: TerminalId, b: TerminalId, ratio: f32); // the split separating a|b; clamped 0.05..=0.95
  pub fn neighbor(&self, from: TerminalId, dir: FocusDir, area: Rect) -> Option<TerminalId>;
}
pub enum Removal { Removed, WasLast, NotFound }
/// Pure: cell-size → grid dims, min 2 cols × 1 row.
pub fn grid_dims(rect: Rect, cell_w: f32, cell_h: f32) -> (u16, u16);
```

- [x] **Step 1: Failing tests:**
  - `split_right_halves_area`: rects for a 100×50 area are (0,0,50,50) and (50,0,50,50).
  - `split_down_halves_area`.
  - `nested_split_order_is_reading_order`.
  - `remove_collapses_parent`: after splitting A→B then removing B, the layout equals `Leaf(A)`.
  - `remove_last_reports_was_last`.
  - `ratio_is_clamped`: setting 0.0 stores 0.05.
  - `neighbor_left_right_up_down`: on a 2×2 grid built by splits, each direction gives the expected id; at the edge it's `None`.
  - `grid_dims_respects_minimum`: a tiny rect gives (2,1).
- [x] **Steps 2–4:** red, implement, green with `scripts/check.sh`.
- [x] **Step 5:** Commit `feat(jetty-core): split layout tree`.

---

### Task 3: Model, lifecycle, pacer, session records, ports

**Files:** create `crates/jetty-core/src/{model.rs,lifecycle.rs,pacer.rs,session.rs,ports.rs}`.

**Interfaces (Produces):**
```rust
// session.rs
pub struct SessionRecord { pub id: SessionId, pub cwd: Option<String>, pub title: String, pub closed_at_unix: u64 }
pub struct RecentlyClosed { cap: usize, items: VecDeque<SessionRecord> } // newest first; cap 50; push_front evicts oldest
// ports.rs
pub trait SessionStore { fn load(&self) -> Result<Vec<SessionRecord>, StoreError>; fn save(&self, items: &[SessionRecord]) -> Result<(), StoreError>; }
#[derive(Debug, thiserror::Error)] pub enum StoreError { #[error("{0}")] Io(String), #[error("corrupt store: {0}")] Corrupt(String) }
// model.rs
pub struct TerminalInfo { pub id: TerminalId, pub title: String, pub cwd: Option<String>, pub exited: bool }
pub struct Tab { pub id: TabId, pub layout: Layout, pub focused: TerminalId, pub custom_title: Option<String> }
pub struct Workspace { pub id: WorkspaceId, pub name: String, pub tabs: Vec<Tab>, pub active_tab: usize, pub shown_in: Option<WindowId>, pub detached_at: Option<u64> }
// lifecycle.rs — the whole server-side model; pure; every mutation returns Effects for the adapter layer to execute
pub struct Model { /* IdGen, workspaces, terminals: BTreeMap<TerminalId, TerminalInfo>, recently: RecentlyClosed */ }
pub enum Effect { SpawnTerminal { id: TerminalId, cwd: Option<String> }, KillTerminal(TerminalId), PersistRecentlyClosed, WorkspaceChanged(WorkspaceId), CloseWindow(WindowId), ServerMayExit }
impl Model {
  pub fn new(recent: Vec<SessionRecord>) -> Self;
  pub fn attach_window(&mut self, w: WindowId, now_unix: u64) -> (WorkspaceId, Vec<Effect>); // most recently detached else new "workspace-N" with one tab
  pub fn detach_window(&mut self, w: WindowId, now_unix: u64) -> Vec<Effect>;
  pub fn new_tab(&mut self, ws: WorkspaceId, cwd: Option<String>) -> Vec<Effect>;
  pub fn split(&mut self, ws: WorkspaceId, target: TerminalId, dir: SplitDir) -> Vec<Effect>; // new terminal inherits target's cwd
  pub fn close_terminal(&mut self, t: TerminalId, now_unix: u64) -> Vec<Effect>; // records session; removes from layout; an empty tab is removed; a workspace left with zero tabs is removed and its window closes (Effect::CloseWindow), as Windows Terminal does
  pub fn close_tab(&mut self, ws: WorkspaceId, tab: TabId, now_unix: u64) -> Vec<Effect>;
  pub fn terminal_exited(&mut self, t: TerminalId, now_unix: u64) -> Vec<Effect>; // same as close_terminal but no Kill
  pub fn quit_all(&mut self, now_unix: u64) -> Vec<Effect>;
  pub fn reopen_closed(&mut self, ws: WorkspaceId, session: SessionId) -> Vec<Effect>; // new tab in that cwd; removes record
  pub fn set_title(&mut self, t: TerminalId, title: String); pub fn set_cwd(&mut self, t: TerminalId, cwd: String);
  pub fn focus(&mut self, ws: WorkspaceId, t: TerminalId); pub fn select_tab(&mut self, ws: WorkspaceId, index: usize); pub fn move_tab(&mut self, ws: WorkspaceId, from: usize, to: usize);
  pub fn should_exit(&self, connected_clients: usize) -> bool; // no live terminals and no clients
  pub fn workspace(&self, id: WorkspaceId) -> Option<&Workspace>; pub fn terminal(&self, id: TerminalId) -> Option<&TerminalInfo>; pub fn recently_closed(&self) -> &[SessionRecord];
}
// pacer.rs (times are passed in; no Instant::now inside core)
pub struct PushPacer { /* refresh_hz, ema_draw_ms, last_push: Option<Duration>, in_flight: Vec<u64> */ }
impl PushPacer {
  pub const MAX_IN_FLIGHT: usize = 2;
  pub fn new() -> Self;                                // refresh 60
  pub fn set_refresh_hz(&mut self, hz: f32);           // clamp 1..=1000
  pub fn frame_done(&mut self, seq: u64, draw_ms: f32);// EMA alpha 0.2; removes seq
  pub fn min_interval(&self) -> Duration;              // max(1/hz, ema)
  pub fn ready_at(&self, now: Duration) -> Option<Duration>; // None if in-flight full; Some(now) if interval elapsed; else Some(last+interval)
  pub fn pushed(&mut self, seq: u64, now: Duration);
}
```

- [x] **Step 1: Failing tests (lifecycle):**
  - `first_attach_creates_workspace_1_with_one_tab`: effects contain exactly one `SpawnTerminal`.
  - `detach_then_attach_reuses_workspace`
  - `two_attaches_never_share_a_workspace`: attaching W1 and W2 with no detached workspaces gives distinct ids, both shown.
  - `attach_prefers_most_recently_detached`
  - `close_terminal_records_session_and_persists`: the record has cwd and title; `PersistRecentlyClosed` is emitted.
  - `closing_last_terminal_closes_window_and_removes_workspace`
  - `split_inherits_cwd`
  - `quit_all_kills_every_terminal_and_records_sessions`
  - `reopen_closed_spawns_in_cwd_and_removes_record`
  - `recently_closed_caps_at_50`
  - `should_exit_only_when_no_terminals_and_no_clients`
- [x] **Step 2: Failing tests (pacer):**
  - `idle_push_is_immediate`: a new pacer has `ready_at(t) == Some(t)`.
  - `in_flight_limit_blocks`: after two `pushed` calls without `frame_done`, it returns `None`.
  - `frame_done_frees_slot`
  - `min_interval_tracks_refresh`: at 120 Hz it's about 8.33 ms.
  - `slow_draws_stretch_interval`: ten `frame_done(…, 40.0)` calls at 60 Hz give `min_interval` ≥ 30 ms.
  - `ready_after_interval_when_recently_pushed`: a push at 0, queried at 5 ms with 60 Hz, gives `Some(16.67ms)`.
- [x] **Steps 3–4:** implement, green.
- [x] **Step 5:** Commit `feat(jetty-core): model, lifecycle, push pacer, session records`.

---

### Task 4: Protocol

**Files:** create `crates/jetty-protocol/src/{lib.rs,messages.rs,framing.rs,row.rs,caps.rs}`.

**Interfaces (Produces):**
```rust
pub const PROTO_VERSION: u32 = 1;
// row.rs
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)] pub enum Color { Default, Indexed(u8), Rgb(u8, u8, u8) }
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)] pub struct Style { pub fg: Color, pub bg: Color, pub flags: u16 } // BOLD=1 ITALIC=2 UNDERLINE=4 INVERSE=8 DIM=16 WIDE=32 STRIKE=64 HIDDEN=128
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)] pub struct Run { pub style: Style, pub text: String } // WIDE: each base char spans 2 cells; zero-width chars attach to the preceding base char
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)] pub struct EncodedRow { pub index: u16, pub runs: Vec<Run> }
pub struct RowBuilder { /* reusable buffers */ } impl RowBuilder { pub fn push_cell(&mut self, ch: char, zerowidth: &[char], style: Style); pub fn finish(&mut self, index: u16) -> EncodedRow; }
pub fn decode_row(row: &EncodedRow, cols: u16, out: &mut Vec<DecodedCell>); // DecodedCell { text: SmallStr/String, style, wide_spacer: bool }
// messages.rs (all #[non_exhaustive], serde)
pub enum ClientMsg { Hello { proto: u32, client_version: String }, Pace { refresh_hz: f32 }, FrameDone { seq: u64, draw_ms: f32 },
  Input { term: TerminalId, bytes: Vec<u8> }, Paste { term: TerminalId, text: String }, Resize { term: TerminalId, cols: u16, rows: u16 },
  Scroll { term: TerminalId, delta: i32 }, ScrollToBottom { term: TerminalId }, Mouse { term: TerminalId, event: MouseEvent },
  SelectText { term: TerminalId, start: (i32, u16), end: (i32, u16), block: bool }, // (line relative to viewport top incl. scroll, col)
  NewTab { cwd_from: Option<TerminalId> }, Split { term: TerminalId, dir: SplitDir }, CloseTerminal { term: TerminalId }, CloseTab { tab: TabId },
  Focus { term: TerminalId }, SelectTab { index: u32 }, MoveTab { from: u32, to: u32 }, RenameTab { tab: TabId, title: Option<String> },
  ReopenClosed { session: SessionId }, QuitAll, Detach }
pub enum ServerMsg { Welcome { proto: u32, server_version: String }, Incompatible { server_proto: u32, server_version: String },
  Workspace(WorkspaceView), TermUpdate(TermUpdate), SelectedText { text: String }, ClosedSessions(Vec<SessionView>),
  ForegroundBusy { term: TerminalId, busy: bool }, Notice { text: String } }
pub struct TermUpdate { pub term: TerminalId, pub seq: u64, pub cols: u16, pub rows: u16, pub changed: Vec<EncodedRow>, pub full: bool,
  pub cursor: CursorView, pub modes: Modes, pub display_offset: u32, pub history: u32 }
pub struct Modes { pub app_cursor: bool, pub app_keypad: bool, pub bracketed_paste: bool, pub alt_screen: bool, pub mouse: MouseMode, pub sgr_mouse: bool, pub focus_events: bool }
pub enum MouseMode { Off, Click, Drag, Motion }
pub struct CursorView { pub row: u16, pub col: u16, pub visible: bool, pub shape: CursorShape } pub enum CursorShape { Block, Beam, Underline }
pub struct MouseEvent { pub kind: MouseKind, pub button: u8, pub col: u16, pub row: u16, pub mods: u8 } pub enum MouseKind { Press, Release, Move, WheelUp, WheelDown }
pub struct WorkspaceView { pub id: WorkspaceId, pub name: String, pub tabs: Vec<TabView>, pub active_tab: u32 }
pub struct TabView { pub id: TabId, pub title: String, pub layout: LayoutView, pub focused: TerminalId }
pub enum LayoutView { Leaf(TerminalId), Split { dir: SplitDir, ratio: f32, a: Box<LayoutView>, b: Box<LayoutView> } }
pub struct SessionView { pub id: SessionId, pub title: String, pub cwd: Option<String> }
// framing.rs: write_msg / FrameReader (port from spike/proto incl. tests); caps.rs: MAX_FRAME=64MiB, MAX_DIM=1000, MAX_INPUT=1MiB, MAX_PASTE=10MiB, MAX_TITLE=256
pub fn validate_client_msg(m: &ClientMsg) -> Result<(), CapError>;
```
The protocol crate depends on `jetty-core` only for the id and `SplitDir` types; re-export them with serde via `#[serde(remote)]` or mirror types. **Ruling for the implementer:** mirror the ids as protocol newtypes with `From` conversions, so serde never enters `jetty-core`.

- [x] **Step 1: Failing tests:**
  - Framing (ported): `reads_frames_split_across_reads`, `two_frames_in_one_read_both_returned`, `eof_mid_frame_is_error`, `oversized_length_rejected`.
  - `roundtrip_every_message_variant`
  - `row_encoding_merges_identical_styles`: "ab" plain then "c" bold gives 2 runs.
  - `row_roundtrip_with_wide_and_combining`: cells `['日', spacer, 'e'+U+0301, 'x']` decode back to the same 4 cells (`wide_spacer` at index 1).
  - `validate_rejects_oversized`: `Resize` 2000×10, `Input` of 2 MiB and `Paste` of 11 MiB all give `Err`.
- [x] **Steps 2–4:** red, implement, green.
- [x] **Step 5:** Commit `feat(jetty-protocol): messages, framing, compact rows, caps`.

---

### Task 5: Terminal emulation wrapper

**Files:** create `crates/jetty-term/src/{lib.rs,term.rs,osc.rs,encode.rs,modes.rs}`.

**Interfaces (Produces):**
```rust
pub struct TermState { /* Term<Listener>, Processor, OscScanner, palette-independent */ }
pub enum TermEvent { Title(String), ResetTitle, Cwd(String), PtyWrite(Vec<u8>), Bell }
impl TermState {
  pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self;
  pub fn feed(&mut self, bytes: &[u8], events: &mut Vec<TermEvent>); // OSC 7 sniffed by OscScanner (handles splits across calls); alacritty events mapped
  pub fn resize(&mut self, cols: u16, rows: u16);
  pub fn scroll(&mut self, delta: i32); pub fn scroll_to_bottom(&mut self);
  pub fn take_damage(&mut self) -> Damage;        // Full | Rows(Vec<u16>) | None ; clears damage
  pub fn snapshot_rows(&self, rows: &[u16], out: &mut Vec<RawRow>); // copies cells (under lock); RawRow reuses buffers
  pub fn cursor(&self) -> CursorView; pub fn modes(&self) -> Modes; pub fn display_offset(&self) -> u32; pub fn history(&self) -> u32;
  pub fn text_between(&self, start: (i32, u16), end: (i32, u16), block: bool) -> String; // via bounds_to_string; viewport-relative lines
  pub fn mouse_report(&self, ev: &MouseEvent) -> Option<Vec<u8>>; // SGR (1006) when enabled, else X10 when mode on; None when Off
}
pub fn encode_rows(raw: &[RawRow], builder: &mut RowBuilder, out: &mut Vec<EncodedRow>); // outside the lock
pub fn sanitize_title(s: &str) -> String; // strip C0/C1 controls, cap 256 chars
```

- [x] **Step 1: Failing tests** (with `insta` snapshots of screen text where useful):
  - `feed_text_damages_row_0`
  - `modes_are_reported_in_update`: `\e[?1h` sets `app_cursor`, `\e[?2004h` sets `bracketed_paste`, `\e[?1049h` sets `alt_screen`, `\e[?1002h\e[?1006h` sets mouse `Drag` with `sgr`.
  - `osc7_sets_cwd`: `\e]7;file://host/home/u/my%20dir\a` gives `Cwd("/home/u/my dir")`.
  - `osc7_split_across_feeds`
  - `osc7_rejects_non_file_urls`: an `http://` URL gives no event.
  - `title_is_sanitized_and_capped`: a 1,000-char title with control characters gives ≤256 chars and no controls.
  - `da_query_produces_pty_write`: `\e[c` gives a `PtyWrite`.
  - `scrollback_scroll_changes_offset`: after 100 lines, `scroll(5)` makes `display_offset == 5`.
  - `text_between_extracts_selection`
  - `mouse_event_encoded_sgr_when_reporting`: a press at (3,4) with button 0 gives `\e[<0;4;5M`.
  - `encode_rows_matches_screen`: an `insta` snapshot of the decoded text.
- [x] **Steps 2–4:** red, implement, green.
- [x] **Step 5:** Commit `feat(jetty-term): emulation wrapper, OSC 7/title, modes, selection, mouse`.

---

### Task 6: PTY I/O (reader/parser thread, writer thread)

**Files:** create `crates/jetty-pty/src/{lib.rs,io.rs,spawn.rs}`.

**Interfaces (Produces):**
```rust
pub struct SpawnSpec { pub shell: Vec<String>, pub cwd: Option<String>, pub cols: u16, pub rows: u16, pub scrollback: usize, pub env: Vec<(String, String)> } // TERM=xterm-256color, COLORTERM=truecolor
pub struct TerminalHandle { pub state: Arc<parking_lot::Mutex<TermState>>, /* writer tx, master, child */ }
pub trait TerminalSink: Send + Sync { fn damaged(&self, t: TerminalId); fn events(&self, t: TerminalId, ev: Vec<TermEvent>); fn exited(&self, t: TerminalId, code: Option<i32>); }
impl TerminalHandle {
  pub fn spawn(id: TerminalId, spec: SpawnSpec, sink: Arc<dyn TerminalSink>) -> Result<Self, PtyError>;
  pub fn write(&self, bytes: Vec<u8>);              // to writer thread (unbounded; caps enforced upstream)
  pub fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError>; // master + state
  pub fn foreground_is_shell(&self) -> bool;        // master.process_group_leader() == child pid
  pub fn kill(&self);
}
```
**Reader loop:** read into a reusable 1 MiB buffer. After each read, try more reads (non-blocking, `O_NONBLOCK` on the master fd via `jetty-platform`), up to 1 MiB in total. Then lock the state once, feed the whole batch, collect events and unlock. Call `sink.damaged(id)` (which the sink coalesces) and `sink.events` only if there are events. `PtyWrite` events are routed straight to this terminal's writer.

- [x] **Step 1: Failing tests** (integration, real PTY):
  - `echo_output_reaches_state`: `sh -c 'printf hi'` makes row 0 start with "hi" within 2 s.
  - `writer_delivers_input`
  - `large_paste_into_flooding_program_does_not_deadlock`: `stty raw -echo; yes` plus 512 KiB of `x\n`; the state keeps changing for 3 s afterwards (ported from the spike).
  - `exit_reported_with_code`: `exit 3` gives `exited(Some(3))`.
  - `foreground_is_shell_false_while_sleep_runs`: spawn the interactive `sh -i` and write `sleep 2\n`. Within 1 s `foreground_is_shell()` is `false`, and after 3 s it's `true`.
  - `damaged_is_coalesced`: a 1 MB `yes` burst calls `damaged` far fewer times than there were reads (the count is less than bytes/4096).
- [x] **Steps 2–4:** red, implement, green.
- [x] **Step 5:** Commit `feat(jetty-pty): batched reader/parser thread, writer thread, foreground detection`.

---

### Task 7: Platform and persistence adapters

**Files:** create `crates/jetty-platform/src/{lib.rs,paths.rs,socket.rs,proc.rs}` and `crates/jetty-persist/src/{lib.rs,store.rs}`.

**Interfaces (Produces):**
```rust
// jetty-platform
pub const APP_ID: &str = "jetty";
pub fn runtime_dir() -> Result<PathBuf, PlatformError>; // $XDG_RUNTIME_DIR/jetty (create 0700; refuse if owned by another uid or mode wider than 0700)
pub fn socket_path() -> Result<PathBuf, PlatformError>; pub fn state_dir() -> PathBuf; pub fn config_path() -> PathBuf;
pub fn listen() -> Result<interprocess::local_socket::Listener, PlatformError>; // GenericFilePath; stale socket removed only if connect fails
pub fn connect() -> Result<interprocess::local_socket::Stream, PlatformError>;
pub fn own_euid() -> u32; pub fn peer_is_us(s: &Stream) -> bool;
pub fn set_nonblocking(fd: RawFd) -> io::Result<()>; // unsafe fcntl, SAFETY documented
pub fn proc_cwd(pid: i32) -> Option<String>;          // /proc/<pid>/cwd fallback
// jetty-persist
pub struct JsonSessionStore { path: PathBuf } impl JsonSessionStore { pub fn new(dir: &Path) -> Self; } impl SessionStore for JsonSessionStore // file "recently-closed.json" { "version": 1, "items": [...] }; atomic write via tmp + rename; mode 0600
```

- [x] **Step 1: Failing tests:**
  - `runtime_dir_created_0700`, with `XDG_RUNTIME_DIR` pointed at a temp dir.
  - `runtime_dir_rejects_wide_permissions`
  - `stale_socket_is_replaced`
  - `listen_connect_roundtrip_and_peer_is_us`
  - `store_roundtrip`
  - `store_missing_file_is_empty`
  - `store_corrupt_file_reports_corrupt_and_is_preserved`: the bad file is renamed `*.corrupt-<ts>`, never silently deleted.
  - `store_write_is_atomic`: a temp file is used.
- [x] **Steps 2–4:** red, implement, green.
- [x] **Step 5:** Commit `feat(jetty-platform,jetty-persist): socket paths, peer checks, session store`.

---

### Task 8: Settings

**Files:** create `crates/jetty-config/src/{lib.rs,settings.rs,watch.rs,keys.rs}`.

**Interfaces (Produces):**
```rust
#[derive(Deserialize, Clone, Debug, PartialEq)] #[serde(default, deny_unknown_fields)]
pub struct Settings { pub font: FontSettings, pub colors: ColorScheme, pub tabs: TabSettings, pub scrollback_lines: usize, pub emoji_font: String, pub keys: KeyOverrides, pub shell: Option<Vec<String>> }
pub struct FontSettings { pub family: Option<String>, pub size_px: f32 }                // default None (system monospace), 14.0
pub struct TabSettings { pub style: TabStyle } pub enum TabStyle { Wrap, Scroll }        // default Wrap
pub struct ColorScheme { pub foreground: Rgb, pub background: Rgb, pub cursor: Rgb, pub selection: Rgb, pub palette: [Rgb; 16] } // default: the spike palette
pub struct KeyOverrides(pub BTreeMap<String /*action*/, String /*chord e.g. "ctrl+shift+t"*/>);
pub fn load(path: &Path) -> Result<Settings, ConfigError>; // missing file → defaults; errors carry line/col
pub fn watch(path: &Path, on_change: impl Fn(Result<Settings, ConfigError>) + Send + 'static) -> Result<Watcher, ConfigError>; // notify, debounced 200ms
// keys.rs
pub enum Action { NewTab, ClosePane, SplitRight, SplitDown, FocusLeft, FocusRight, FocusUp, FocusDown, NextTab, PrevTab, Copy, Paste, ScrollPageUp, ScrollPageDown, FontBigger, FontSmaller, FontReset, SelectAll }
pub struct Chord { pub ctrl: bool, pub shift: bool, pub alt: bool, pub key: String }
pub fn parse_chord(s: &str) -> Result<Chord, ConfigError>;
pub fn default_bindings() -> Vec<(Chord, Action)>; // exactly the Global Constraints list
pub fn bindings(overrides: &KeyOverrides) -> Result<Vec<(Chord, Action)>, ConfigError>; // rejects bare ctrl+letter
```

- [x] **Step 1: Failing tests:**
  - `missing_file_gives_defaults`
  - `partial_file_merges_with_defaults`
  - `unknown_key_is_error_with_location`
  - `default_bindings_match_spec`: a table check for all 18 actions.
  - `bare_ctrl_letter_override_rejected`
  - `watch_reports_change`, using a temp file, edited, then received within 2 s.
- [x] **Steps 2–4:** red, implement, green.
- [x] **Step 5:** Commit `feat(jetty-config): settings, live reload, key bindings`.

---

### Task 9: Server orchestration

**Files:**
- Create `crates/jetty-server/src/{lib.rs,router.rs,client.rs,listener.rs,error.rs}`.
- Create `crates/jetty-server/tests/{session.rs,pacing.rs,lifecycle.rs,security.rs}`.
- Create `apps/server/src/main.rs`.
- Create the threading ADR and the protocol ADR in `docs/adr/` (next free numbers).

**Interfaces (Produces):**
```rust
pub struct ServerConfig { pub shell: Vec<String>, pub scrollback: usize, pub store: Box<dyn SessionStore + Send> }
pub fn run(listener: Listener, cfg: ServerConfig) -> Result<(), ServerError>; // returns when Model::should_exit
```

**Threads:**
- The **accept loop**. For each connection it spawns a handshake thread (2 s timeout, peer check, `Hello`→`Welcome`/`Incompatible`).
- A **reader thread per client**. It decodes messages, runs `validate_client_msg`, and sends `RouterMsg::FromClient` to the router.
- A **session thread per client**. It owns the `PushPacer` and the outgoing socket writes:
  - it waits on its wake channel (`bounded(1)`, fed by the terminal sink's `damaged` for terminals shown in its window, or by the router), on `FrameDone` and pace messages, or on the pacer deadline;
  - when ready, for each damaged visible terminal: lock, `take_damage`, `snapshot_rows`, unlock, `encode_rows`, send `TermUpdate`.
- The **router thread** owns the `Model`. It applies client commands, executes `Effect`s (spawn and kill via `TerminalHandle`, persist via the store), sends `Workspace` views and handles terminal events (title, cwd, exit, `PtyWrite`).
- **Visibility:** a terminal is visible to a client if it's in that client's workspace's active tab. Switching tab forces `full: true` for the newly visible terminals.

- [x] **Step 1: Failing integration tests** (real server on a temp `XDG_RUNTIME_DIR`, test client helper):
  - `session.rs`:
    - `attach_gets_workspace_and_full_update`
    - `input_is_echoed`
    - `detach_and_reattach_keeps_terminals_running`: set a marker variable, detach, reattach, then `echo $MARK`.
    - `second_client_gets_separate_workspace`
    - `new_tab_split_close_reflected_in_workspace_view`
    - `title_and_cwd_propagate`
  - `pacing.rs`:
    - `idle_echo_is_pushed_without_waiting`: the update arrives within 10 ms of the PTY output, measured from the input send. Assert < 50 ms to allow for scheduling.
    - `unacked_client_gets_at_most_two_updates`
    - `slow_client_stretches_interval`: after reporting `draw_ms = 50` for 10 frames, the gap between updates under flood is ≥ 40 ms.
    - `large_paste_does_not_block_router`: during a 10 MiB paste into `stty raw; yes`, a `NewTab` command is applied within 1 s.
  - `lifecycle.rs`:
    - `close_tab_records_recently_closed_and_survives_restart`: restart the server with the same state dir; `ClosedSessions` contains it.
    - `reopen_closed_starts_in_cwd`
    - `quit_all_ends_server`
    - `server_exits_when_no_terminals_and_no_clients`
  - `security.rs`:
    - `silent_client_does_not_block_others`
    - `oversized_resize_rejected_not_applied`
    - `incompatible_proto_gets_incompatible`
- [x] **Step 2:** red.
- [x] **Step 3:** Implement the server and the `apps/server` main:
  - `--foreground` flag (default: daemonize via `setsid`, with stdio to a log file in `state_dir`);
  - `tracing` to a log file;
  - shell from settings or `$SHELL`.
  - Write the threading and protocol ADRs from spec §4.1–4.2.
- [x] **Step 4:** Green, and run the tests five times under load with `stress` equivalents. No flakes; timeouts are for liveness only, never tight latency (except the one 50 ms bound above, which is documented in the test).
- [x] **Step 5:** Commit `feat(jetty-server): router, client sessions with feedback pacing; threading and protocol ADRs`.

---

### Task 10: Renderer (rewrite to standards)

**Files:** create `crates/jetty-render/src/{lib.rs,atlas.rs,boxdraw.rs,grid.rs,pipeline.rs,shader.wgsl}`.

**Interfaces (Produces):**
```rust
pub struct RenderShared { /* pipeline, sampler, atlas texture(s), Atlas */ } // one per window, stored in egui_wgpu CallbackResources
pub struct GridView { pub cols: u16, pub rows: u16, pub cells: Vec<DecodedCell>, pub cursor: CursorView, pub dirty_rows: Vec<u16>, pub selection: Option<SelRange> }
pub struct GridRenderer { /* per-terminal instance buffer + slot layout like the spike */ }
impl RenderShared { pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, fonts: &FontSettings, emoji_font: &str, colors: &ColorScheme, scale: f32) -> Self; pub fn cell_size(&self) -> (f32, f32); pub fn set_colors(&mut self, c: &ColorScheme); pub fn set_font(&mut self, f: &FontSettings, scale: f32); }
impl GridRenderer { pub fn new(device: &wgpu::Device) -> Self; pub fn prepare(&mut self, shared: &mut RenderShared, device: &wgpu::Device, queue: &wgpu::Queue, grid: &mut GridView, viewport_px: [f32; 2]) -> PrepareStats; pub fn paint(&self, shared: &RenderShared, pass: &mut wgpu::RenderPass<'static>); }
pub struct TermCallback { pub term: TerminalId } // impl egui_wgpu::CallbackTrait; looks up GridRenderer by id
// boxdraw.rs (pure)
pub fn box_segments(ch: char) -> Option<&'static [Segment]>; // U+2500–257F lines (light/heavy/double), U+2580–259F blocks as fractional rects
```

**Rules:**
- The atlas starts at 512² and doubles up to 4096²; it uploads only dirty sub-rectangles.
- Glyphs are clipped to their cell span (one cell, or two for wide).
- Selection is drawn as a background tint.
- Underline, strike and dim are drawn; `HIDDEN` draws only the background.
- Cursor shapes come from `CursorView`.
- Colors are resolved client-side from `ColorScheme` (`Color::Default`/`Indexed`/`Rgb`).

- [x] **Step 1: Failing tests** (pure logic):
  - `box_light_horizontal_spans_cell_width`
  - `block_lower_half_is_bottom_half_rect`
  - `color_resolution_indexed_and_default`
  - `atlas_grows_when_full_and_marks_dirty_rect_only`
  - `wide_glyph_clip_is_two_cells`
- [x] **Steps 2–4:** red, implement, green.
- [x] **Step 5:** Commit `feat(jetty-render): grid renderer with partial atlas uploads, procedural box drawing, clipping`.

---

### Task 11: Client logic (connection, input, shortcuts, selection)

**Files:** create `crates/jetty-ui/src/{lib.rs,conn.rs,input.rs,shortcuts.rs,selection.rs}`.

**Interfaces (Produces):**
```rust
// conn.rs — connection state machine, testable without a socket via a Transport trait
pub enum ConnState { Connecting, Ready, Incompatible { server_version: String }, ServerGone }
pub trait Transport: Send { fn send(&mut self, m: &ClientMsg) -> io::Result<()>; fn recv_timeout(&mut self, d: Duration) -> io::Result<Option<ServerMsg>>; }
pub struct Connection<T: Transport> { /* state, outgoing queue, reader thread → incoming channel + repaint callback */ }
pub fn connect_or_start_server(start: impl Fn() -> io::Result<()>) -> Result<Connection<SocketTransport>, UiError>; // try connect; else start server and retry for 2s
// input.rs
pub fn key_to_bytes(key: egui::Key, mods: egui::Modifiers, modes: &Modes) -> Option<Vec<u8>>; // incl. app-cursor SS3 arrows, Alt→ESC prefix, F1–F12, Home/End/PgUp/PgDn/Ins/Del
pub fn paste_bytes(text: &str, modes: &Modes) -> Result<Vec<u8>, PasteError>; // bracketed when enabled; strips ESC [201~ from content; >10MiB → TooLarge
// shortcuts.rs
pub fn match_action(bindings: &[(Chord, Action)], key: egui::Key, mods: egui::Modifiers) -> Option<Action>;
// selection.rs
pub struct Selection { pub term: TerminalId, pub anchor: (i32, u16), pub head: (i32, u16), pub kind: SelKind } pub enum SelKind { Cell, Word, Line }
impl Selection { pub fn range(&self) -> ((i32, u16), (i32, u16)); pub fn extend_word(&mut self, row: &[DecodedCell]); }
```

- [x] **Step 1: Failing tests:**
  - `arrows_use_csi_by_default`
  - `arrows_use_ss3_in_app_cursor_mode`: up gives `\eOA`.
  - `alt_letter_prefixes_escape`
  - `ctrl_letters`
  - `f_keys`
  - `paste_is_bracketed_when_enabled`
  - `paste_strips_embedded_end_marker`
  - `oversized_paste_is_refused`
  - `shortcuts_match_defaults`: Ctrl+Shift+T gives `NewTab`; Ctrl+T gives `None`, so it goes to the shell.
  - `selection_word_extends_to_word_boundaries`
  - `selection_range_is_ordered`
  - `client_reports_server_gone`: a fake transport returning EOF moves `ConnState` to `ServerGone`.
  - `incompatible_server_state`
- [x] **Steps 2–4:** red, implement, green.
- [x] **Step 5:** Commit `feat(jetty-ui): connection state machine, key/paste encoding, shortcuts, selection model`.

---

### Task 12: Client chrome (tabs, panes, menus) and app

**Files:** create `crates/jetty-ui/src/{tabs.rs,panes.rs,menus.rs,app.rs}` and `apps/client/src/main.rs`.

**Interfaces (Produces):**
```rust
// tabs.rs (pure layout math, tested) + egui widget
pub fn tab_rows(widths: &[f32], available: f32, style: TabStyle) -> Vec<Vec<usize>>; // Wrap: greedy rows; Scroll: single row
// panes.rs
pub fn separators(layout: &LayoutView, area: Rect) -> Vec<Separator>; // hit-test rects for drag-resize (4px grab)
// app.rs
pub struct ClientApp { /* Connection, Settings + watcher, views by TerminalId (GridView), selection, focus, font scale */ }
impl eframe::App for ClientApp { fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame); fn on_exit(&mut self); }
// apps/client main: flags --screenshot FILE MS (ported), --foreground-server (debug)
```

**Behavior:** this follows spec §6.3 exactly.
- The menu bar has File, Edit and View. The right-click menus are as specified.
- When `ForegroundBusy` is true, the close-pane and close-tab confirmation dialog appears.
- Recently closed is a submenu built from `ClosedSessions`.
- The "server stopped" banner has a Restart button.
- Each frame: drain incoming messages; apply `TermUpdate` to the `GridView`s; send `FrameDone { seq, draw_ms }` after prepare; send `Pace { refresh_hz }` on start and on monitor change (from `egui::ViewportInfo` if available, otherwise 60).
- Resizing panes sends `Resize` messages, coalesced to at most one per terminal per frame.
- Mouse events go to the server when `Modes.mouse != Off` and Shift isn't held. Otherwise the mouse does selection.

- [x] **Step 1: Failing tests:**
  - `wrap_puts_overflow_on_next_row`
  - `scroll_style_is_single_row`
  - `separators_cover_each_split`
  - `separator_drag_maps_to_ratio`
- [x] **Step 2:** red.
- [x] **Step 3:** Implement it.
- [x] **Step 4:** Unit tests green. Then check the GUI with `--screenshot` against a running server (Read the PNG):
  - two tabs with one split, in wrap style;
  - `btop` in a pane;
  - box-drawing has no gaps;
  - emoji, CJK and selection highlight look right;
  - the menu bar is visible.
  - Close and reopen the client: the tabs persist.
  - **Owner check:** type in the GUI, drag a separator, right-click menus, copy and paste, scroll back.
- [x] **Step 5:** Commit `feat(jetty-ui): tab bar, split panes, menus, client app`.

---

### Task 13: Merge gate and docs

**Files:**
- Create `scripts/bench-slice.sh`. It reuses `spike/bench` helpers (Alacritty and vtebench in `spike/target/bench`) and runs the slice against the spike, interleaved.
- Modify `docs/superpowers/plans/2026-12-05-v1-plan-a-usable-slice.md` to record the results.
- Modify `CLAUDE.md` (status) and `docs/engineering/standards.md` §8 (async runtime decided: threading ADR).

- [x] **Step 1:** Run `scripts/bench-slice.sh` (3 rounds): `cat` 100 MB, plus vtebench `scrolling`, `scrolling_fullscreen` and `dense_cells`, for `jetty` vs `spike-socket` vs Alacritty. Expected: `jetty` ≥ spike on every case (within noise; report medians and the ratio).
- [x] **Step 2:** Idle CPU over 30 s (server + client) is about 0%. RSS: client under 100 MB, server under 10 MB base.
- [x] **Step 3:** Record the numbers in a "Results" section of this plan. Merging is blocked if any check fails; investigate with `perf` (flat profile works at `perf_event_paranoid=2`) before deciding.
- [x] **Step 4:** Update `CLAUDE.md` and the standards. Commit `docs: plan A results, status`.
- [x] **Step 5:** Tell the owner how to install it for daily use: `cargo install --path apps/client` and `cargo install --path apps/server`, plus a `.desktop` file (`scripts/install-desktop.sh` writes `~/.local/share/applications/jetty.desktop`). Write the script in this step.

---

## Results

**Status: gate decided — Plan A lands with one recorded waiver (below). Owner checks (Task 12 on-screen check, desktop install) are pending.**

**Gate decision (2026-12-06, under the rule the owner approved after the diagnosis: "pass if jetty matches the spike within noise; otherwise land with the remaining gap recorded as a waiver owned by Plan B, provided jetty reaches ≥ 80% of Alacritty"):**
- `scrolling`: jetty beats the spike (0.97). Passes.
- `scrolling_fullscreen`, `dense_cells`: +1 ms against the spike, which is vtebench's resolution. Counted as within noise; both are ≥ 0.80 of Alacritty (0.86, 1.00).
- `cat` 100 MB: 1.07× the spike, sample ranges overlapping, 0.88 of Alacritty. **Waived**; Plan B owns closing it. The remaining cost is kernel read time on the parse thread (diagnosis); a separate read thread (rejected, R52) was the only measured way to remove it.
- Idle CPU and memory: pass.
- Not met, and not part of this gate: `scrolling` at 0.71 of Alacritty (the spike is 0.69). This is Plan B's spec §7 gate.
- Alternatives considered: stay blocked until Plan B reaches parity; supersede ADR-0011 with a read thread (1.06× in experiments). Evidence that would make this call wrong: a 3-round re-run where jetty's `cat` sample range no longer overlaps the spike's, or a user-visible lag under a streaming agent.

### After R52 (parse after each read, lock per read, memmem OSC scan)

Run on 2026-12-06 from 11:30 local on branch HEAD 852422c, screen unlocked (`LockedHint=no` checked before and after each script, no interruptions), owner hands off. Commands: `cargo build --release --workspace`, `scripts/bench-slice.sh` (3 rounds, interleaved, 2 hyperfine runs per round for `cat`), `scripts/bench-idle-mem.sh`. All three terminals at 103x28.

Environment: governor `performance`, load average 0.52 0.37 0.31 (slice) and 2.42 1.24 0.64 (idle run start), kernel 7.3.7-2-cachyos, AMD Ryzen AI Max+ PRO 395 (Radeon 8060S), KDE Plasma Wayland.

| Case (medians) | Alacritty | spike-socket | jetty | jetty/spike | jetty/alacritty | Gate: jetty >= spike within noise | Spec §7: Alacritty/jetty >= 0.80 |
|---|---|---|---|---|---|---|---|
| `cat` 100 MB (s) | 0.894 | 0.950 | 1.013 | 1.07 | 1.13 | PASS (sample ranges overlap) | yes (0.88) |
| vtebench `scrolling` (ms) | 107 | 154 | 150 | 0.97 | 1.40 | PASS | no (0.71) |
| vtebench `scrolling_fullscreen` (ms) | 6 | 6 | 7 | 1.17 | 1.17 | marginal: 1 ms resolution, ratio above 1.10 | yes (0.86) |
| vtebench `dense_cells` (ms) | 8 | 7 | 8 | 1.14 | 1.00 | marginal: 1 ms resolution, ratio above 1.10 | yes (1.00) |

`cat` samples (s): Alacritty 0.871 0.946 0.965 0.910 0.858 0.879; spike 1.061 1.019 0.897 0.947 0.895 0.953; jetty 1.088 1.011 1.045 0.982 0.964 1.015. vtebench medians are whole milliseconds (the tool's resolution); samples (Alacritty/spike/jetty): scrolling 70/51/51, scrolling_fullscreen 311/257/253, dense_cells 1054/1148/1016.

| Idle (one window, idle `sleep` shell) | Result | Gate |
|---|---|---|
| CPU over 30 s, server + client | jetty 0.00% (Alacritty 0.00%) | PASS |
| Client RSS | 90.8 MiB (93,004 KiB; Alacritty 99,280 KiB) | PASS (< 100 MB) |
| Server RSS | 6.5 MiB (6,676 KiB) | PASS (< 10 MB) |

### Before R52 (history)

Run on 2026-12-05 (restarted 22:12 local; an earlier partial run was discarded because the owner was using the desktop), screen unlocked, owner hands off. Commands: `cargo build --release --workspace`, `scripts/bench-slice.sh` (3 rounds, interleaved, 2 hyperfine runs per round for `cat`), `scripts/bench-idle-mem.sh`. All three terminals at 103x28 (jetty `--grid 103x28`, Alacritty `window.dimensions`, spike's fixed window).

Environment: governor `performance`, load average 1.01 0.91 0.50 at start of the benchmark and 2.33 1.50 0.78 at start of the idle run, kernel 7.3.7-2-cachyos, AMD Ryzen AI Max+ PRO 395 (Radeon 8060S), KDE Plasma Wayland.

| Case (medians) | Alacritty | spike-socket | jetty | jetty/spike | jetty/alacritty |
|---|---|---|---|---|---|
| `cat` 100 MB (s; 6 samples each) | 0.897 | 0.967 | 1.349 | 1.40 | 1.50 |
| vtebench `scrolling` (ms) | 110 | 156 | 147 | 0.94 | 1.34 |
| vtebench `scrolling_fullscreen` (ms) | 6 | 6 | 10 | 1.67 | 1.67 |
| vtebench `dense_cells` (ms) | 8 | 7 | 10 | 1.43 | 1.25 |

`cat` samples (s): Alacritty 0.887 0.908 0.968 0.999 0.835 0.840; spike 0.966 0.972 0.967 1.002 0.877 0.949; jetty 1.339 1.364 1.358 1.359 1.288 1.338 (no overlap with spike). vtebench medians are whole milliseconds (the tool's resolution), so the two small cases are coarse; sample counts: scrolling 69/51/53, scrolling_fullscreen 309/258/238, dense_cells 1047/1125/890 (Alacritty/spike/jetty).

| Idle (one window, idle `sleep` shell) | Result |
|---|---|
| CPU over 30 s, server + client | jetty 0.20% (Alacritty 0.00%) |
| Client RSS | 90.7 MiB (92,872 KiB) |
| Server RSS | 4.9 MiB (5,036 KiB) |

Raw: `jetty-server=5036KiB jetty=92872KiB`; Alacritty 100280 KiB.

| Gate | Target | Result | Verdict |
|---|---|---|---|
| `cat` 100 MB | jetty <= spike (noise) | 1.40x spike | FAIL |
| `scrolling` | same | 0.94x | PASS |
| `scrolling_fullscreen` | same | 1.67x (10 vs 6 ms) | FAIL |
| `dense_cells` | same | 1.43x (10 vs 7 ms) | FAIL |
| Idle CPU | about 0% | 0.20% | PASS |
| Client RSS | < 100 MB | 90.7 MiB (tight) | PASS |
| Server RSS | < 10 MB | 4.9 MiB | PASS |

### Profile of the failing `cat` case (flat, `perf record -F 1999 -m 16`, `perf report --stdio`)

99.6% of server samples are on the PTY reader thread (`jetty-pty-read`); the session thread is 0.35%, so push, pacing and encoding are not the bottleneck. Top server symbols:

- `alacritty_terminal ... Handler::input` 34.6%
- `Row::reset` 25.4% (scrolling a full screen of rows)
- `jetty_term::TermState::feed` 12.4%
- `terminal_attribute` 6.4% and `attrs_from_sgr_parameters` 5.7% (SGR parsing)
- `OscScanner::scan` 3.2%, `ParamsIter::next` 2.4%, `from_utf8` 2.2%, `memchr` 1.3%

So the extra time sits in server-side emulation and its wrapper (`feed` plus `OscScanner`, about 15% on top of the parser itself), not in the transport or the client. The client profile (707 samples) is dominated by startup (wgpu device and shader setup, hashing, `decode_row` 2.4%) and shows no hot loop. Cause is not confirmed beyond this (for example whether the spike fed the parser larger chunks or without OSC scanning); that needs a comparative profile of the spike server and is Plan B work. No product code was tuned.

**Next step:** Plan B (performance) or an investigation task: profile `feed` vs the spike's feed path (chunking, lock hold, `OscScanner`), and the fullscreen/dense cases. Do not merge Plan A until the gate is met or the owner accepts the deviation.

### Diagnosis (2026-12-05, 22:24-22:46)

No product code changed. The experiments ran in a throwaway worktree at d0a0165, with variants chosen by environment variables on the server. The client was unchanged. Same machine and settings as above, all at 103x28, session unlocked. The session locked twice; runs taken while it was locked were thrown away. The full write-up (raw numbers, experiment diff, scripts) is `.superpowers/sdd/2026-12-05-v1-plan-a-usable-slice/diagnosis-report.md`, which is local and not committed.

**Method.** Runs were interleaved like `bench-slice.sh`: private XDG dirs, `shell = [...]`, `--grid 103x28` and `BENCH_TAG`. The command inside each terminal timed itself:
`s=$(date +%s%N); cat spike-100mb.txt; e=$(date +%s%N); echo $s $e >> F`. The spike first runs `read x` and starts when the client sends a newline.

From the launch time, the client exit time, `s` and `e`:
- **startup** = `s` − launch;
- **drain** = `e` − `s`, which is how fast the terminal empties the PTY;
- **shutdown** = exit − `e`.

**Startup and drain, 5 interleaved rounds, medians:**

| | startup | drain | shutdown | wall |
|---|---|---|---|---|
| Alacritty | 57 ms | 805 ms | 16 ms | 877 ms |
| spike | 68 ms | 874 ms | 22 ms | 963 ms |
| jetty | 66 ms | 1264 ms | 25 ms | 1354 ms |

The whole wall-time gap (391 ms) is drain (390 ms).

**Threads during the `cat`.** Measured from `/proc/<pid>/task/*/schedstat` and `status`, sampled from inside the terminal just before and after the `cat`; 3 runs each:

| Terminal | Thread that parses: CPU, voluntary context switches | Separate read thread |
|---|---|---|
| jetty | `jetty-pty-read`: 1093-1156 ms (90% of drain), 96-99k switches | none |
| spike | `core`: 798-867 ms (99.6%), 3-20 switches | `pty-read`: 140 ms, 17k switches |
| Alacritty | `PTY_reader`: 774-840 ms (99%), 784-1143 switches | none (reads and parses on one thread) |

**User-space counters.** `perf stat -e cycles:u,instructions:u --per-thread`, 3 runs each:

| Thread | instructions:u | cycles:u | cache misses |
|---|---|---|---|
| jetty reader | 13.21 G | 4.38 G | same as spike |
| spike `core` | 12.48 G | 3.99 G | same as jetty |

Jetty runs 5.8% more user-space instructions; its other ~230 ms of CPU is kernel time (read, poll and wake-ups) on the thread that parses. The flat profiles have the same shape: `Row::reset` is 22-24% in both, and `OscScanner::scan` is 3.5% in jetty.

**Reader counters (experiment build), base algorithm.** Per 100 MB:
- about 180k `read()` calls averaging about 600 B, each preceded by a `poll(0)`;
- about 2,400 batches averaging 43 KiB, so the 1 MiB cap is never reached;
- about 350 ms in `read_batch`, of which about 230 ms is in `poll(0)`, plus about 880-910 ms in `feed`.

`read_batch` plus `feed` add up to the whole drain: reading and parsing never overlap. The loop reads until nothing is immediately available and only then parses. While it parses, the writer can get only about 64 KiB (the kernel's tty buffer) ahead before it blocks. While it reads, nothing is parsed.

**Variants.** Two blocks of 5 interleaved rounds (v2, v3), each with its own spike runs; ratios are against the spike of the same block. Values are medians, with ranges in brackets.

| Variant (server only) | ADR-0011 | drain (ms) | vs spike | wall (ms) |
|---|---|---|---|---|
| spike (v2 / v3) | – | 890 [819-897] / 871 [853-899] | 1.00 | 981 / 964 |
| Alacritty (v2) | – | 850 [773-856] | 0.96 | 927 |
| jetty d0a0165, unmodified (v2) | yes | 1237 [1165-1246] | 1.39 | 1329 |
| base: experiment build, current algorithm (v2 / v3) | yes | 1235 / 1273 | 1.39 / 1.46 | 1328 / 1359 |
| `b64k`: 64 KiB batch cap (v2) | yes | 1219 | 1.37 | 1309 |
| `b256k`: 256 KiB batch cap (v2) | yes | 1224 | 1.38 | 1322 |
| `noosc`: no OSC 7 scan (v2) | yes | 1237 | 1.39 | 1326 |
| `nopush`: session never snapshots or pushes (v2) | yes | 1228 | 1.38 | 1321 |
| `single`: one `read()` per feed (v2) | yes (one lock and one damage signal per read) | 1026 [932-1035] | 1.15 | 1113 |
| `inter`: parse after each read, read again while data is ready, up to 1 MiB; damage signal per read (v2 / v3) | yes | 1024 / 995 | 1.15 / 1.14 | 1113 / 1089 |
| **`inter2`**: like `inter`, one damage signal per batch (v3) | **yes** | **961 [922-982]** | **1.10** | **1051** |
| `inter2` + no OSC scan (v3) | yes | 956 | 1.10 | 1048 |
| `inter` / `inter2` + damage wake only when newly dirty (v3) | yes | 984 / 975 | 1.13 / 1.12 | 1073 / 1058 |
| `thread`: separate read thread, `bounded(16)` channel of `Vec`s, as in the spike (v2 / v3) | **no** | 955 / 921 [912-984] | 1.07 / 1.06 | 1046 / 1012 |
| `thread` + damage wake only when newly dirty (v3) | no | 922 | 1.06 | 1015 |

Reader counters for the interleaved variants: about 18.5k reads of about 5.6 KiB each, `read` about 64 ms, `feed` 880-950 ms. Lock waits were measured in the reader as contended `try_lock` followed by `lock`. In every variant, waits totalled 0.1-3 ms per 100 MB (at most about 120 contended locks).

**vtebench, one round.** The session locked after round 1, so each case has one 3 s run per terminal; samples are whole milliseconds.

| Case (median ms, × spike) | spike | jetty d0a0165 | base | `inter2` | `thread` |
|---|---|---|---|---|---|
| `scrolling` | 154 | 143.5 (0.93) | 149 (0.97) | 154 (1.00) | 153 (0.99) |
| `scrolling_fullscreen` (mean) | 5 (5.46) | 10 (9.68) | 10 (9.76) | 7 (7.27), 1.40 | 6 (6.29), 1.20 |
| `dense_cells` (mean) | 7 (7.43) | 10 (9.90) | 9 (9.56) | 9 (9.03), 1.29 | 7 (7.42), 1.00 |

**Verdicts:**
- **H1 (client startup and shutdown costs): refuted.** Startup plus shutdown is 91 ms for jetty and 90 ms for the spike.
- **H2 (reading and parsing on one thread): confirmed as the main mechanism, with a correction.** The cost comes from the read-everything-then-parse batch loop, not from having one thread. Alacritty reads and parses on one thread and matches the spike. Parsing after each read (`inter2`) recovers 312 ms of the 402 ms gap in block v3. A separate read thread recovers another 40 ms.
- **H3:**
  - Lock contention with the session's snapshots: refuted. Lock waits were 3 ms or less, and `nopush` made no difference.
  - `poll()` overhead: part of the H2 read phase. The `poll(0)` calls take about 230 ms and almost always report data, so they mostly wait for more data to arrive.
  - The 1 MiB batch: refuted. Batches average 43 KiB, cache misses are the same as the spike's, and 64 KiB or 256 KiB caps make no difference.
  - `Row::reset`: refuted as a jetty-specific cost; it has the same share of the profile in the spike.
  - OSC scan: about 3.5% of the profile, but no measurable change in drain (within noise).
  - The roughly 150 ms that seemed tied to client painting: not reproduced. `nopush` (no snapshots at all) is unchanged at 1228 ms. The faster drains seen earlier with the session locked remain unexplained; they are not caused by snapshot contention.

**Root causes, ranked by share of the `cat` gap.** The v3 gap is 402 ms (base 1273 vs spike 871).
1. **The batch loop reads everything first, then parses everything: about 78% (312 ms).** Reads of about 600 B, each preceded by a `poll(0)` that waits for more data, run while the parser sits idle.
2. **Reading on the thread that parses, even when interleaved: about 10% (40 ms).** That is the remaining `read()` time, about 64 ms, which the spike runs on another core.
3. **Per-byte overhead in `feed` compared with the spike's feed: about 12% (50 ms), not broken down further.** User-space instructions are +5.8%; the OSC scan accounts for part of it but is not separable from noise.

The extra damage signal per read in `inter` costs a further 34 ms (`inter` vs `inter2`). Waking the session only when a terminal becomes newly dirty does not help.

**Smallest fix: `inter2`.** After the blocking `poll()`:
- read one chunk and feed it at once;
- keep reading and feeding while `poll(0)` reports data, up to the 1 MiB cap;
- signal damage once per batch.

This is about 30 lines in `jetty-pty/src/io.rs` and stays within ADR-0011: one reader/parser thread, no channel send per read, damage coalesced per batch. The lock is taken once per read (about 5.6 KiB) instead of once per batch, which changes only the ADR's wording ("one short lock hold per batch"). An amendment covers that; no superseding ADR is needed.

Measured effect:
- `cat` drain: 1273 → 961 ms (1.46x → 1.10x the spike); wall about 1050 ms vs 964 ms;
- `scrolling_fullscreen`: 1.40x the spike (one round);
- `dense_cells`: 1.29x the spike (one round).

**`inter2` does not close the gate on its own** (target: no slower than the spike).

The only variant measured at or near parity is the separate read thread: `cat` 1.06x, `scrolling_fullscreen` 1.20x, `dense_cells` 1.00x (vtebench from one round). That design contradicts ADR-0011 (a channel send per read, which ADR-0011 rejected on the spike's hand-off profile). Adopting it needs a superseding ADR and the owner's decision.

Alacritty reaches 0.96x on one thread, so a single-thread path to parity probably exists, but none was measured. Candidates for Plan B:
- hold the lock across the interleaved batch, as Alacritty does;
- trim per-feed and per-byte wrapper costs.

The vtebench numbers need ≥3 rounds before any merge decision.

### Gate fix (R52) and re-measurement

Parsing after each read (the `inter2` variant above) is implemented in `jetty-pty/src/io.rs`, with the OSC 7 scanner finding OSC starts with `memmem`. The headless drain benchmark, `tools/jetty-drainbench` (an in-process server plus a non-GUI client), measures:

| Case | Drain |
|---|---|
| Before the fix | 1064 ms |
| After the fix | 837 ms |
| Spike | 769 ms |

The headless drain is within about 9% of the spike's. The windowed benchmarks were re-run on the fixed code; see "After R52" at the top of Results.

### Installing for daily use (owner)

```
cargo install --path apps/server
cargo install --path apps/client
scripts/install-desktop.sh     # writes ~/.local/share/applications/jetty.desktop (idempotent)
```

`~/.cargo/bin` must be on `PATH` (the desktop entry runs `jetty`; the client starts `jetty-server` itself when none is running). These were deliberately not run by the implementer.

## Deviations from this plan

Controller rulings R1-R52 (there is no R35) that changed or clarified the plan, by task. Full text: the SDD ledger.

- **Task 1:** R1 crate directories are `crates/jetty-*` (standards §1.2 updated). R37 `cargo deny` ignores RUSTSEC-2026-0192 (ttf-parser unmaintained, via cosmic-text).
- **Execution order (Tasks 6/7):** R2 Task 7 before Task 6 (T6 needs the platform fd helpers).
- **Task 3:** R5 no `Clock` trait (time passed as arguments). R6 `Model::rename_tab`. R14 recently-closed is a `Vec`, newest first. R15 `IdGen::starting_after` seeds ids past loaded records. R16/R16a lifecycle details (workspace naming, focus after close, active tab after removal, effects of quit). R10 workspaces are `workspace-N`; no layout persistence.
- **Task 4:** R7 title/cwd/exit travel in full `Workspace` views; `Pace`/`FrameDone` carry pacing. R17 `#[non_exhaustive]` on protocol types. R18/R20 row wire format: one char per cell, zero-width chars separate. R19 protocol depends on core for conversions. R21 `LayoutView` is a flat preorder vec with depth and ratio validation.
- **Task 5:** R22 `take_damage` fills a caller buffer. R23 colour mapping; OSC 4/10/11, OSC 52 and size requests ignored. R24 `text_between` viewport-relative lines (superseded by R45: live-relative), X10 clamp at 223. R25 synchronized-update deadline handled by the reader.
- **Tasks 6-7:** R3 no `O_NONBLOCK` on the PTY master; `poll`-based `readable_now`/`poll_readable`. R4 `TerminalIo`/`TerminalSpawner` traits from the spec. R26 prefer `rustix` safe wrappers; R28 `dup_raw_fd` is the one `unsafe` (jetty-platform has crate-local lints). R27 `create_private_file`. R29 single instance via `flock` `ServerLock`. R30/R30b child exit via pidfd, SIGKILL escalation on a one-shot thread. R8 explicit-path variants so tests never mutate env.
- **Task 8:** R31 `SelectAll` default Ctrl+Shift+A and the key-name set. R32 watcher watches the parent directory, 200 ms debounce.
- **Task 9:** R9 foreground-busy polled every 500 ms. R33 ADRs 0011/0012 are provisional numbers. R34 `ServerConfig` and sink design. R42 busy covers all terminals of the workspace.
- **Task 10:** R11 egui/wgpu signatures follow the real 0.38 crates. R38 glyph-box bound is 16 cells (256 px floor), at most atlas edge - 2, so 136 px colour-emoji bitmaps are not rejected.
- **Task 11:** R13 review-focus test locations (T5, T11). R36 `ServerMsg::WindowClosed` and `ConnState::Closed`. R39 xterm key encodings.
- **Task 12:** R12 owner check not blocking. R40 Ctrl+C/V go to the shell; paste only via Ctrl+Shift+V or Shift+Insert. R41 split ratios are server-owned (`ClientMsg::SetRatio`). R43 the Incompatible banner has no restart action (needs a version-independent shutdown path); its text says how to restart.
- **Task 13:** R44 benchmark design (private XDG dirs, spike tools from the main checkout, server started in `--prepare`).
- **Final review fixes (whole-branch review):**
  - R45: `SelectText` lines are live-relative (0 = top of the live screen); the server resolves them with its own scroll position. The client clears a selection when an update changes rows it covers, changes `history`, or moves `display_offset` other than toward the user's own scroll.
  - R46: the client drains its inbox in `logic()` (runs while hidden) and acks only after drawing, so credit pauses pushes for a hidden window. The router sends a view on a title change only for a tab's focused terminal (and only if a tab title changed); each client's outbox keeps only the newest pending `Workspace` and `ClosedSessions`.
  - R47: Quit and End Everything always confirms.
  - R48: `TerminalIo::cwd()` (from `/proc`) backs NewTab, Split (`Model::split` takes a fallback folder) and closed-session records when the shell reports no folder; tab titles fall back to the folder name, then `terminal`. The busy poll also refreshes folder-derived titles.
  - R49: Scroll delta clamp; emulator resized before the PTY under its lock; 16 zero-width chars per cell (`jetty_protocol::MAX_ZEROWIDTH_PER_CELL`); `MAX_SPLIT_DEPTH = 32`; adjacency tolerance 0.5 px; Alt+= no longer splits; Ctrl+/, Ctrl+2..8, Ctrl+Space and Ctrl+Backspace encodings; a bad `shell` setting falls back to `$SHELL`, then `/bin/sh`, with a notice (`ServerConfig::fallback_shells`, `jetty_server::shell_choice`).
  - R50: hidden client option `--grid COLSxROWS`; benchmarks at 103x28 for all three terminals; `listening_unix` requires the listen flag; `own_pids` returns 0.
  - R51: `PROTO_VERSION = 2` with golden-bytes tests; ADR-0012 Wire evolution rule.
  - R52: the reader/parser thread parses after each read and reads again while `poll` reports data, up to 1 MiB per batch, with one damage signal per batch (was: read the whole batch, then parse). ADR-0011 amended; no superseding ADR. Cost if wrong: the windowed re-run misses the gate, and the separate-read-thread design (which needs a superseding ADR) comes back.

## Open follow-ups

- **Gate:** re-run the two benchmark scripts on the R52 code with the screen unlocked and fill in the Results table (above).
- **Owner checks:** Task 12 on-screen check (typing, separator drag, right-click menus, copy/paste, scrollback, Restart button); install for daily use.
- **PRIORITY deferred minors:**
  - jetty-pty: final output can be lost if the child exits between the pty and pidfd poll checks (re-check the pty with a zero timeout before returning).
  - jetty-server: a dropped oversized update does not re-queue its terminal, so it stays stale until the next damage. `ForegroundBusy` messages are not coalesced (they are sent only on change, so a client that stops reading still queues one per busy flip).
  - jetty-server: `fsync` of Recently closed runs on the router thread (a slow disk stalls every client's commands); move persistence off the router.
  - jetty-server: no panic isolation around the router's calls into alacritty (`scroll`, `resize`, `mouse_report`, `text_between`): a panic there ends the router and the server.
  - jetty-render: a second eviction during the prepare retry pass leaves stale UVs (loop until the epoch is stable); the 8192-entry glyph cache cap is reachable with large windows of distinct CJK (raise it to at least the visible cell count).
- **Deferred from the final review:**
  - Selection anchoring by absolute line (needs a server scroll counter), so a selection survives output instead of being cleared (R45).
  - Select All over a very large scrollback can produce a `SelectedText` over the 64 MiB frame cap (dropped with a log); chunk it or cap the copy.
  - PRIMARY selection (select-to-copy, middle-click paste).
  - The client's connection reader wakes every 100 ms (`conn.rs` `POLL`) to check whether it was dropped; close the socket to wake it instead.
  - jetty-ui constructs its transport (`SocketTransport`) and the settings watcher itself; the composition root should inject them.
  - criterion benches for the hot paths (row encode/decode, damage, pacer); the workspace dependency is declared but unused.
  - Folder fallback (R48): a terminal that exits on its own has no `/proc` folder left, so its record keeps only an OSC 7 folder; a terminal started in a folder keeps that folder in the model, so after a `cd` without OSC 7 its title shows the starting folder until the shell reports one (the model does not tell a spawn folder from a reported one).
  - Alt with punctuation keys (for example Alt+=, now that it no longer splits) sends the bare character, not ESC + character; `key_to_bytes` encodes Alt only for letters, digits and space.
- **Plan B (performance):** reusable frame write buffer (`write_msg` allocates per frame); the router blocks on the terminal lock for Resize/Scroll/Mouse/SelectText (feed in ~64 KiB chunks); per-push allocations; renderer: 7 slots per cell, full rebuild on every viewport change, per-row `write_buffer`.
- **Other:** version-independent shutdown path for the Incompatible banner (R43); latency measurement after `plan/latency-probe` merges; ADR numbering at merge (0010 is also claimed by latency-probe).
