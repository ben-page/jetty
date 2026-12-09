# V1 Vertical Slice — Design (server core + minimal client)

Date: 2026-12-05 · Status: Draft for owner approval (rev 2: builder-check answers)
Parent spec: `2026-12-04-jetty-design.md` (§5 architecture, §5.1 vocabulary, §5.2 lifecycle, §6 performance, §7.1–7.2, §7.9)
Binding: `docs/engineering/standards.md`, ADR-0001…0009. Inputs: `docs/superpowers/spike/2026-12-v0-results.md`.

## 1. Intent

The first production code. The smallest terminal the owner would **use daily**, built on the real architecture: a background server that owns the terminals, and a client window that views them. Later plans widen both sides (multi-window, floating panes, palette, git, agents, Overview).

**Success:** the owner switches to it as their daily Linux terminal. It meets the §6 gates. Closing the window and reopening the app finds every tab still running.

## 2. Goals, non-goals, anti-goals

**Goals (in this slice)**

Server:
- the domain model and lifecycle rules from parent §5.1–5.2;
- terminals with correct emulation, working-folder and title tracking;
- a feedback-tuned push protocol;
- a per-user socket with peer checks;
- session records and Recently closed on disk.

Client:
- one window, with a tab bar that wraps or scrolls (a setting);
- splits, resized by dragging, with keyboard focus movement;
- scrollback via the wheel and Shift+PgUp/PgDn;
- mouse selection, copy and paste;
- detach and reattach;
- a basic menu bar (File / Edit / View);
- right-click menus on tabs and panes;
- keyboard shortcuts that stay clear of the shell (Windows Terminal–based, with arrow splits);
- procedural box drawing and correct emoji;
- a minimal TOML settings file.

**Non-goals (later plans):**
- multiple windows and tab drag-out;
- floating or stacked panes;
- the command palette and workspace switcher;
- git context, agent status, the activity panel, Overview, tray and notifications;
- profiles, ligatures, restore after reboot, shell integration scripts;
- Windows and macOS.

**Anti-goals:**
- a regression against the §6 targets;
- any keystroke echo waiting on a timer;
- anything that blocks a terminal's PTY read/parse loop;
- shortcuts that clash with shells, editors or Claude Code;
- UI reachable only by keyboard.

## 3. Constraints

- Rust 1.100, edition 2024, Linux (X11 and Wayland); code stays portable (ADR-0005).
- Standards in full: layering (`core` is pure), typed errors, no `unwrap`, lints, rustdoc, TDD, conventional commits, worktree per plan.
- Licenses: MIT OR Apache-2.0 dependencies only (`deny.toml`).

## 4. Approaches (decided with the owner)

### 4.1 Threading: one I/O thread per terminal (CHOSEN)

- **The spike's design lost about 47% of headless scrolling time to cross-thread hand-offs.** Measured with `perf`, flat profile: crossbeam send/recv/wake plus libc, against about 28% in actual emulation. The cause was every small PTY read becoming an allocation plus a channel send.
- **Chosen design:**
  - Each terminal has a **reader/parser thread**. It parses after each read, taking the lock per read, and reads again while data is ready (`poll`, no `O_NONBLOCK`), up to 1 MiB per batch. It signals damage once per batch (ADR-0011 amendment, ruling R52).
  - Each terminal has a separate **input writer thread** (deadlock rule, standards §1.4).
  - A server **update thread** snapshots changed rows under the lock and encodes them **outside** it.
- **Scale:** two threads per terminal is fine at 20–30+ terminals. Threads sleep in `read`, use a few KB of resident memory each, and start in microseconds, against tens to hundreds of ms of shell startup. Precedent: Alacritty and WezTerm.
- Terminal I/O sits behind a `TerminalIo` interface so it can switch to an epoll multiplexer if hundreds of terminals ever matter.
- **Rejected: tokio everywhere.** It adds weight, PTYs still need blocking threads, and the profile shows we need fewer hand-offs, not a different scheduler.
- **Settles standards §8 "async runtime": no tokio in the server core** (threading ADR).

### 4.2 Update protocol: feedback-tuned push (CHOSEN; the owner's idea refined)

- **Push when there's something new.** An idle terminal's keystroke echo goes out immediately.
- **The client reports its pace:**
  - On attach and when it changes: `ClientPace { refresh_hz, recent_frame_ms }`.
  - With every acknowledgement: `FrameDone { seq, draw_ms }`.
- **The server keeps per-client state:**
  - a credit window, at most `MAX_IN_FLIGHT = 2` unacknowledged updates;
  - a minimum push interval `max(1000/refresh_hz, ema(draw_ms))` ms.
- **During floods** the server coalesces damage. If the client falls behind (slow GPU, minimized window), the interval stretches. When it catches up, the interval shrinks.
- **Rejected:**
  - a fixed timer, which adds up to one tick of latency to every echo;
  - a client request per frame, which is extra round trips for the same information the acks already carry.

### 4.3 Vertical slice versus server-first

- **Chosen: vertical slice.** The owner can use it early, and performance work happens on real code.
- Server-first was rejected because it means weeks with nothing usable.

## 5. Architecture

Crates (standards §1.2; names use the `jetty-` prefix (ADR-0010)):

| Crate | Responsibility in this slice |
|---|---|
| `jetty-core` | Pure domain: ids, `Window`/`Workspace`/`Tab`/`Terminal`/`Session` types, the split layout tree, lifecycle state machine and rules, pacing math (`PushPacer`), session-record model. Ports: `SessionStore`, `Clock`. |
| `jetty-protocol` | Versioned wire types and framing (postcard, length-prefixed, 64 MiB cap), compact row encoding (attribute runs, palette-indexed colors), size caps. |
| `jetty-term` | Wrapper around `alacritty_terminal`: feed bytes, damage → changed rows, scrollback viewport, selection text extraction, OSC 7 cwd and title capture, PTY-write responses (DA/DSR) routed to the writer. |
| `jetty-pty` | `TerminalIo` implementation: spawn shell (portable-pty), reader/parser thread, writer thread, resize, exit detection. |
| `jetty-persist` | `SessionStore` implementation: session records, Recently closed, and the detached-workspace layout as JSON files under `$XDG_STATE_HOME/<app>/` (atomic write-rename). |
| `jetty-config` | TOML settings with live reload: font family/size, color scheme, tab style (wrap/scroll), scrollback lines, keybinding overrides. Validation with clear errors. |
| `jetty-server` (lib) | Orchestration: server event loop, client registry, per-client pacer, socket listener with peer checks and handshake timeout. |
| `jetty-render` | The wgpu grid renderer (rewritten to the standards from the spike's lessons): partial atlas uploads, procedural box/block drawing, emoji font routing, glyphs drawn over a background layer (ADR-0026). |
| `jetty-ui` | egui chrome: tab bar, split panes, menus, context menus, selection, scrollback UI, shortcuts. |
| `jetty-platform` | Linux: socket path and peer credentials, process-cwd fallback via `/proc`. |
| `apps/server`, `apps/client` | Thin composition roots. The client starts the server if it isn't running. |

Data flow:
- PTY → reader thread → `Term` (under its lock) → update thread snapshots damaged rows → encode → client writer → socket.
- Client → socket → server reader → routes: input to the terminal's writer thread; resize and layout commands to the core model; `FrameDone` to the pacer.

## 6. Behavior details

### 6.1 Model and lifecycle (parent §5.1–5.2, slice subset)

- **Window:** one per client, showing exactly one workspace. A workspace is shown in at most one window.
- **Workspace (my call, following parent §7.7):** launching the app attaches the new window to the **most recently detached** workspace if one exists. Otherwise it creates a new workspace, auto-named `workspace-1`, `workspace-2` and so on. Launching the app again while a window is open therefore gives a **second window with its own workspace**, as terminals normally behave. After closing two windows, two launches reopen both. No switcher is needed yet.
- **Tab:** contains a split layout tree of terminals:
  - binary splits, horizontal or vertical, each with a ratio;
  - the minimum pane size is 2 columns × 1 row in cells;
  - one focused terminal per tab.
- **Closing a terminal or tab** ends its process and records the session in Recently closed:
  - the record holds the working folder plus the last title, standing in for the last command until shell integration exists;
  - if a non-shell foreground process is running, the client confirms first;
  - the server reports `foreground_is_shell` using the PTY's foreground process group compared with the shell's pid.
- **Closing the window** detaches the workspace; terminals keep running. Reopening the app reattaches to the `default` workspace with its tabs and layout.
- **File → "Quit and end everything"** always asks first ("This ends every terminal in every workspace, including detached ones."), then ends all terminals; their sessions go to Recently closed.
- **Reopening a Recently closed session** starts a shell in its folder.
- **The server** exits when there are no live terminals and no clients.
- **What's persisted (my call):** only Recently closed (session records), so it survives server exit and reboot. Workspace layouts aren't persisted in this slice. A launch after "Quit and end everything", a crash or a reboot shows one fresh tab, with Recently closed available. Rebuilding layouts from disk is restore-after-reboot, which is version 2.

### 6.2 Protocol essentials

- **Versioned handshake:** `Hello { proto, client_version }` is answered with `Welcome { proto, server_version }` or `Incompatible { … }`. A newer client facing an older server says so and offers to restart the server (parent §5.3).
- **Server → client:**
  - `WorkspaceState` (full model on attach, then deltas);
  - `TermUpdate { term, seq, rows: [EncodedRow], cursor, scroll: { offset, total } }`;
  - `TermTitle`;
  - `TermCwd`;
  - `TermExited`;
  - `ClosedSessions`.
- **Client → server:**
  - `Input`, `Resize`, `Scroll`;
  - `SelectText { term, range }`, answered with `SelectedText`;
  - `NewTab`, `Split`, `Close`, `Focus`, `MoveTab`, `ReopenClosed`, `QuitAll`;
  - `ClientPace`, `FrameDone`.
- **Selection** is kept client-side as cell ranges. Text extraction happens server-side, because the server holds the scrollback.
- **Scrollback viewport** is server-side: the client sends `Scroll { delta | to_bottom }`, and updates carry the viewport rows.

### 6.3 Client UI (parent §7.1–7.2, slice subset)

- **Tab bar:** wrap (default) or scroll. Each tab shows the title from OSC or the working folder's basename. Middle-click closes a tab, and drag reorders tabs. A "+" button opens a new tab.
- **Panes:** a 1 px separator, resized by dragging. The focused pane gets a subtle border.
- **Shortcuts (Linux; Windows Terminal–based, with arrow-key splits):**
  - Ctrl+Shift+T new tab, Ctrl+Shift+W close pane;
  - Alt+Shift+Right / Alt+Shift+Down split (the arrow names the direction, as Alt+Arrow does for focus);
  - Alt+Arrow focus pane;
  - Ctrl+Tab / Ctrl+Shift+Tab switch tab;
  - Ctrl+Shift+C / Ctrl+Shift+V copy and paste;
  - Shift+PgUp/PgDn scroll;
  - Ctrl+Plus / Ctrl+Minus / Ctrl+0 font size.
  - All are overridable in settings. Nothing uses bare Ctrl+letter (it goes to the shell).
- **Menus:**
  - File: New Tab, Split Right, Split Down, Recently Closed ▸, Close Pane, Close Window (detach), Quit and End Everything.
  - Edit: Copy, Paste, Select All.
  - View: Font +/−, Tab Style ▸.
- **Right-click** on a tab: Close, Close Others, Rename. On a pane: Copy, Paste, Split Right/Down, Close.
- **Mouse:** click to focus; drag to select; double-click selects a word; triple-click selects a line. Mouse reporting goes to apps that request it, and Shift-drag forces a selection.

### 6.4 Rendering fixes carried from the spike (`jetty-render`)

- Atlas: start at 512² and grow; upload only the dirty sub-rectangles.
- Box-drawing (U+2500–257F) and block elements (U+2580–259F) drawn procedurally to fill the cell.
- Glyphs overflow their cells over a background layer drawn first (ADR-0026; the v1 renderer clipped them to their cells).
- The emoji font is a setting (default `Noto Color Emoji`), chosen by Unicode Emoji_Presentation.
- Underline and DIM rendered. Cursor styles: block, beam, underline (from DECSCUSR).

## 7. Performance gates

**Owner's decision: two plans.**
- **Plan A, the usable slice,** merges when it's functionally complete and correct, and **no slower than the v0 spike** on the same benchmarks (interleaved runs). It must also meet the idle-CPU and memory gates below. The owner then uses it daily.
- **Plan B, performance,** is profiling-led. It must pass **every** gate below before it merges.
- **Latency gate (my call):** it applies once `plan/latency-probe` has merged. If Plan A or Plan B finishes first, the latency check becomes a tracked follow-up rather than a blocker.

Gates (all of them apply to Plan B):

- **vtebench** (all 12 cases, interleaved with Alacritty at the same grid, on a quiet machine with the `performance` governor): each case at ≥80% of Alacritty.
- **`cat` of 100 MB:** ≥80% of Alacritty.
- **Idle CPU:** about 0% for server plus client over 30 s.
- **Latency:** `scripts/perf-latency.sh` (from `plan/latency-probe`, once merged) shows the median within one frame of Alacritty's.
- **Memory:** the client is under 100 MB for one window with an idle shell. The server is under 10 MB base plus scrollback at about 24 B per cell. Default scrollback is **10,000 lines** (my call), configurable.
- **Profiling** with `perf` is part of the plan's performance task. Call-graph capture needs `kernel.perf_event_paranoid ≤ 1` (an owner `sysctl`, temporary).

## 8. Testing

- `jetty-core`: unit tests for lifecycle rules, the layout tree (split, close and collapse, resize ratios, min sizes), pacing math, and session-record rules.
- `jetty-protocol`: round-trips, the split/merged frame reader, caps, and the row encoding (golden examples).
- `jetty-term`: `insta` snapshots of screen text for escape sequences, OSC 7/title capture, scrollback, selection extraction, and DA/DSR responses.
- `jetty-pty` and `jetty-server`: integration tests over a real PTY and socket (all of the spike's tests ported), plus pacing under flood, attach/detach, Recently closed, and the large-paste deadlock.
- `jetty-ui` / `jetty-render`: logic tests (shortcut mapping, tab layout math, selection model, box-drawing geometry). The GUI is checked via the client's `--screenshot` mode.
- Benchmarks (`criterion`) for parse→damage→encode and grid apply. vtebench and latency via scripts.

## 9. ADRs to write

- **Threading ADR:** no async runtime in the server core; one I/O thread per terminal.
- **Protocol ADR:** feedback-tuned push.
- ADR numbers are assigned at merge time: take the next free number (0010 is the project name).

## 10. Left to the builder

- Exact encoding of `EncodedRow` (beyond attribute runs plus palette indices).
- The JSON schema of the persist files (versioned).
- Internal module layout within crates.
- The EMA constant for the pacer.
- The default color scheme values.
- Crate choices for TOML (`toml`) and file watching (`notify`), within the license and size rules.
