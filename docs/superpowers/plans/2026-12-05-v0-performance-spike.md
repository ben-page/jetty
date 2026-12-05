# V0 Performance Spike Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a minimal throwaway server + egui client terminal and measure it against Alacritty, to decide whether the chosen stack (egui + own wgpu renderer + client/server split) meets the spec's performance targets.

**Architecture:** A `spike-server` process owns one PTY (portable-pty) and one `alacritty_terminal::Term`. It sends coalesced row-level screen updates over a local socket (interprocess) using length-prefixed postcard frames, with ack-based flow control. A `spike-client` eframe app mirrors the grid and draws it with its own wgpu instanced-quad renderer inside an egui paint callback. The client can also run the server core in-process (`--inproc`) so that the IPC hop can be measured on its own.

**Tech Stack:** Rust 1.100 (edition 2024), eframe/egui/egui-wgpu 0.38, wgpu 31, alacritty_terminal 0.26, portable-pty 0.9, interprocess 2.4, postcard 1.x (`use-std`), serde, cosmic-text 0.19 (font fallback, rasterization via its SwashCache, optional row shaping).

**Spec:** `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` (§4.2, §5.4, §6, §10)

## Global Constraints

- Follow `docs/engineering/standards.md`, with the spike exemption in its §7 (no crate layout, docs or strict lints required, but use `cargo fmt`, typed errors where cheap, and no `unwrap` on I/O paths). Conventional Commits with the scope `spike`.
- When the spike ends, record the toolkit and IPC/encoding outcome as ADRs (confirm or supersede ADR-0002; settle the IPC open decision in standards §8).
- The spike is **throwaway** (§10). It lives in `spike/`, a separate cargo workspace, and none of its code is assumed to carry into v1. Tests are minimal and cover only protocol and grid logic; GUI code is verified by hand.
- Linux only (CachyOS, Wayland). No Windows or macOS work.
- Performance targets (§6), copied verbatim:
  - **Input latency:** keystroke-to-screen on par with Alacritty on the same machine (within ~1 frame).
  - **Throughput:** `cat` of a large file (e.g. 100 MB) and vtebench at ≥80% of Alacritty's speed.
  - **Idle:** ~0% CPU with nothing changing. egui runs in reactive repaint mode, with no continuous redraw.
  - **Memory:** state a budget per session and a base budget for each process after the spike; there's no hard number yet.
- Agent, context and plugin work never blocks the PTY read loop or the render loop. The spike has none, but must keep the PTY read loop on its own thread.
- Measure **renderer, toolkit and IPC hop separately** (§10).
- Do not use `bincode` 3.x (it's a tombstone release). Use postcard 1.x.
- Exit decision (§10):
  - Targets met → continue with egui.
  - Toolkit is the cause → iced fallback.
  - IPC is the cause → optimize transport and keep client/server.
  - Still missing after that → back to the owner.

## Review Focus

1. **A socket read returns half a frame** (or two frames in one read). The reader must reassemble frames, never panic or drop data. → Task 1 test `reads_frames_split_across_reads`.
2. **Wide characters and emoji** (`日本`, `🙂`) take two cells. The update must mark the wide cell and its spacer, and the renderer must not draw over the next cell. → Task 2 test `wide_char_marks_spacer`; manual check in Task 5.
3. **Output faster than the client can draw** (`yes`, `cat` big file). Server memory must stay bounded and the client must see the latest screen, not a backlog. → Task 3 test `unacked_client_gets_at_most_two_updates`.
4. **The client disconnects and reconnects.** The shell must keep running, and the new client must get a full snapshot. This is the architecture's core promise. → Task 3 test `reconnect_gets_snapshot_and_shell_survives`.
5. **Resize during heavy output.** No panic, and the client grid's dimensions match the server's after the next update. → Task 2 test `resize_then_feed_reports_new_dimensions`; Task 4 test `apply_snapshot_with_new_size_reallocates`.

---

## File Structure

```
spike/
  Cargo.toml                    # workspace: proto, server, client
  proto/src/lib.rs              # message types + framing
  proto/tests/framing.rs
  server/src/lib.rs             # pub mod core; pub mod run;
  server/src/core.rs            # TermCore: alacritty_terminal → ServerMsg
  server/src/run.rs             # PTY + socket + flow control
  server/src/main.rs            # spike-server binary (CLI)
  server/tests/core.rs
  server/tests/server.rs        # integration: real PTY + socket
  client/src/main.rs            # CLI: --connect NAME | --inproc, --shape-rows, --metrics FILE
  client/src/grid.rs            # GridMirror
  client/src/input.rs           # egui key → PTY bytes
  client/src/link.rs            # Link: socket or in-process server core
  client/src/app.rs             # eframe App
  client/src/render/mod.rs      # TermRenderer + egui_wgpu CallbackTrait impl
  client/src/render/atlas.rs    # glyph atlas (cosmic-text rasterization)
  client/src/render/shader.wgsl
  client/src/metrics.rs         # per-frame timings → CSV
  client/tests/grid.rs
  client/tests/input.rs
  bench/throughput.sh  bench/idle.sh  bench/memory.sh  bench/README.md
docs/superpowers/spike/2026-12-v0-results.md
```

---

### Task 1: Workspace and protocol crate

**Files:**
- Create: `spike/Cargo.toml`, `spike/proto/Cargo.toml`, `spike/proto/src/lib.rs`
- Test: `spike/proto/tests/framing.rs`

**Interfaces:**
- Produces (`spike_proto`):
```rust
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rgb(pub u8, pub u8, pub u8);
pub mod flags { pub const BOLD: u16 = 1; pub const ITALIC: u16 = 2; pub const UNDERLINE: u16 = 4;
                pub const INVERSE: u16 = 8; pub const WIDE: u16 = 16; pub const WIDE_SPACER: u16 = 32; }
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Cell { pub ch: char, pub fg: Rgb, pub bg: Rgb, pub flags: u16 }
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Row { pub index: u16, pub cells: Vec<Cell> }
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct Cursor { pub row: u16, pub col: u16, pub visible: bool }
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum ServerMsg {
    Snapshot { cols: u16, rows: u16, lines: Vec<Row>, cursor: Cursor },
    Update { seq: u64, cols: u16, rows: u16, changed: Vec<Row>, cursor: Cursor },
    Exited,
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum ClientMsg { Hello { proto: u32 }, Input(Vec<u8>), Resize { cols: u16, rows: u16 }, Ack { seq: u64 } }
pub const PROTO_VERSION: u32 = 1;
pub fn write_msg<W: std::io::Write, T: Serialize>(w: &mut W, msg: &T) -> std::io::Result<()>;
pub struct FrameReader<R> { /* inner + buffer */ }
impl<R: std::io::Read> FrameReader<R> {
    pub fn new(inner: R) -> Self;
    /// Ok(None) on clean EOF at a frame boundary; Err(UnexpectedEof) on EOF mid-frame.
    pub fn read_msg<T: DeserializeOwned>(&mut self) -> std::io::Result<Option<T>>;
}
```
- Framing: `u32` little-endian payload length, then postcard bytes. Reject lengths above 64 MiB with `InvalidData`.

- [ ] **Step 1: Create the workspace.** `spike/Cargo.toml` holds `[workspace] members = ["proto", "server", "client"]` with `resolver = "3"`, plus a `[workspace.dependencies]` table pinning the versions in the Tech Stack line. Set `[profile.release] debug = 1` so profiles are readable. Create empty `server` and `client` crates (`cargo new --lib server`, `cargo new client`) so that the workspace builds. Add a root `.gitignore` containing `spike/target/`.

- [ ] **Step 2: Write the failing tests** in `spike/proto/tests/framing.rs`:
  - `roundtrip_each_message_kind`: write one of each `ServerMsg` and `ClientMsg` into a `Vec<u8>`, read them back in order, `assert_eq!` each, then `assert_eq!(reader.read_msg::<ServerMsg>()?, None)`.
  - `reads_frames_split_across_reads`: wrap the bytes in a `Read` impl that returns at most 3 bytes per call. All messages still read back equal.
  - `two_frames_in_one_read_both_returned`: two frames in one buffer, with a `Read` that returns everything at once. Both are returned.
  - `eof_mid_frame_is_error`: truncate the last byte. `read_msg` returns `Err` with kind `UnexpectedEof`.
  - `oversized_length_rejected`: a header claiming 65 MiB returns `Err` with kind `InvalidData`.

- [ ] **Step 3: Run the tests to make sure they fail.** Run `cd spike && cargo test -p spike_proto`. Expected: compile errors (types not defined).

- [ ] **Step 4: Implement the interfaces above** in `spike/proto/src/lib.rs`. `FrameReader` keeps a `Vec<u8>` buffer and reads until it holds 4 + len bytes.

- [ ] **Step 5: Run the tests to make sure they pass.** Run `cargo test -p spike_proto`. Expected: 5 passed.

- [ ] **Step 6: Commit.**
```bash
git add spike && git commit -m "spike: workspace and framed protocol"
```

---

### Task 2: TermCore — alacritty_terminal to protocol updates

**Files:**
- Create: `spike/server/src/lib.rs`, `spike/server/src/core.rs`
- Test: `spike/server/tests/core.rs`

**Interfaces:**
- Consumes: `spike_proto::{ServerMsg, Row, Cell, Cursor, Rgb, flags}`
- Produces (`spike_server::core`):
```rust
pub struct TermCore { /* Term<NoopListener>, vte ansi Processor, pending_full: bool */ }
impl TermCore {
    pub fn new(cols: u16, rows: u16) -> Self;
    pub fn feed(&mut self, bytes: &[u8]);
    pub fn resize(&mut self, cols: u16, rows: u16);
    /// Changed rows since the last call (uses Term damage tracking), or None if nothing changed.
    pub fn take_update(&mut self, seq: u64) -> Option<ServerMsg>;
    /// Full visible screen; also clears pending damage.
    pub fn snapshot(&mut self) -> ServerMsg;
}
```
- Colors: resolve `Named`/`Indexed` colors to `Rgb` with a fixed built-in 256-color palette. Use default fg `Rgb(0xd8,0xd8,0xd8)` and bg `Rgb(0x18,0x18,0x18)`. Apply INVERSE by setting the flag; the renderer swaps.
- Cursor: hidden if the terminal mode hides it.

- [ ] **Step 1: Write the failing tests** in `spike/server/tests/core.rs`:
  - `feed_text_appears_in_update`: `new(20,5)`, `feed(b"hello")`, `take_update(1)` is an `Update` whose changed row with `index == 0` starts with chars `h e l l o`. The cursor is `{row:0,col:5,visible:true}`.
  - `no_change_returns_none`: after `take_update`, a second `take_update` returns `None`.
  - `color_sgr_resolves_to_rgb`: `feed(b"\x1b[31mR")`. Cell 0's `fg != Rgb(0xd8,0xd8,0xd8)` and its `ch == 'R'`.
  - `wide_char_marks_spacer`: `feed("日".as_bytes())`. Cell 0 has `flags & WIDE != 0` and cell 1 has `flags & WIDE_SPACER != 0`.
  - `resize_then_feed_reports_new_dimensions`: `new(20,5)`, feed 100 lines of `"x\r\n"`, `resize(40,10)`, `feed(b"y")`. The update has `cols == 40 && rows == 10`, and every changed row has `cells.len() == 40`.
  - `snapshot_has_all_rows`: `new(20,5)`, `snapshot()` is a `Snapshot` with 5 lines of 20 cells.

- [ ] **Step 2: Run the tests to make sure they fail.** Run `cargo test -p spike_server --test core`. Expected: compile errors.

- [ ] **Step 3: Implement `TermCore`.**
  - Use `alacritty_terminal::Term` with a no-op `EventListener`, and feed it through `alacritty_terminal::vte::ansi::Processor::advance`.
  - Use `Term::damage()` (or the 0.26 equivalent) for changed lines, then reset damage.
  - Treat full damage as "all rows".
  - Check exact 0.26 method names with docs.rs before writing.

- [ ] **Step 4: Run the tests to make sure they pass.** Run `cargo test -p spike_server --test core`. Expected: 6 passed.

- [ ] **Step 5: Add a headless throughput micro-bench.** It's the baseline for "parser cost without any UI". Add `spike/server/examples/parse_bench.rs`: generate 100 MB of mixed text plus SGR sequences, `feed` it in 64 KiB chunks, and call `take_update` every chunk. Print MB/s. Run `cargo run --release -p spike_server --example parse_bench`. Expected: prints a MB/s figure; record it for Task 6.

- [ ] **Step 6: Commit.**
```bash
git add spike/server && git commit -m "spike: TermCore over alacritty_terminal"
```

---

### Task 3: Server — PTY, socket, flow control, reconnect

**Files:**
- Create: `spike/server/src/run.rs`, `spike/server/src/main.rs`
- Test: `spike/server/tests/server.rs`

**Interfaces:**
- Consumes: `TermCore`, `spike_proto` framing
- Produces:
```rust
pub struct ServerConfig { pub socket_name: String, pub shell: Vec<String>, pub cols: u16, pub rows: u16 }
/// Blocks until the shell exits. One client at a time; a new connection replaces the old one.
pub fn run(cfg: ServerConfig) -> std::io::Result<()>;
pub const MAX_UNACKED: u64 = 2;
```
- Binary: `spike-server --socket NAME [--cols N --rows N] -- SHELL ARGS...`. The default shell is `$SHELL`.
- Socket: interprocess local socket, name in the namespaced form (`GenericNamespaced` / abstract on Linux).

**Threads:**
- **PTY reader:** a blocking 64 KiB read into an mpsc channel.
- **Core thread:** owns `TermCore`. It feeds every chunk it receives. If there's a client and `sent_seq - acked_seq < MAX_UNACKED`, it sends `take_update(next_seq)`, never more often than every 4 ms. Otherwise damage simply accumulates in `Term`, so the next update coalesces everything and memory stays bounded.
- **Socket accept loop:** a new client sends `Hello`; the server checks `PROTO_VERSION`, replies with `snapshot()`, and resets the seq counters.
- **Client reader:** forwards `Input` to the PTY writer, `Resize` to the PTY and core, and `Ack` to the core thread.

On shell exit, send `Exited` and return.

- [ ] **Step 1: Write the failing integration tests** in `spike/server/tests/server.rs`. Start `run` on a thread with a unique socket name per test. The helper `connect(name) -> (FrameReader<_>, impl Write)` sends `Hello`.
  - `snapshot_on_connect_shows_shell_output`: shell is `["sh","-c","printf hi; sleep 5"]`. Read until a message's text contains `hi` (within 2 s).
  - `input_is_echoed`: shell is `["sh"]`. Send `Input(b"echo abc123\n")`, and an update containing `abc123` arrives within 2 s.
  - `unacked_client_gets_at_most_two_updates`: shell is `["sh","-c","yes | head -c 50000000; sleep 5"]`. After the snapshot, never ack. Count the `Update`s received in 1 s, then assert `count <= 2`. Then send `Ack` for each; within 1 s more updates arrive, and the last update's rows contain `y`.
  - `reconnect_gets_snapshot_and_shell_survives`: shell is `["sh"]`. Connect, send `Input(b"export MARK=zz9\n")`, then drop the connection. Connect again: the first message is a `Snapshot`. Send `Input(b"echo $MARK\n")` and expect `zz9` within 2 s.
  - `exit_sends_exited`: shell is `["sh","-c","exit 0"]`. Expect `ServerMsg::Exited` within 2 s, and `run` returns `Ok`.

- [ ] **Step 2: Run the tests to make sure they fail.** Run `cargo test -p spike_server --test server`. Expected: compile errors.

- [ ] **Step 3: Implement `run` and `main`** per the threads description above.

- [ ] **Step 4: Run the tests to make sure they pass.** Run `cargo test -p spike_server --test server`. Expected: 5 passed.

- [ ] **Step 5: Commit.**
```bash
git add spike/server && git commit -m "spike: PTY server with flow control and reconnect"
```

---

### Task 4: Client logic — grid mirror, input mapping, link

**Files:**
- Create: `spike/client/src/grid.rs`, `spike/client/src/input.rs`, `spike/client/src/link.rs`, and `spike/client/src/lib.rs` (exports these for tests)
- Test: `spike/client/tests/grid.rs`, `spike/client/tests/input.rs`

**Interfaces:**
- Consumes: `spike_proto`, `spike_server::core::TermCore`, `spike_server::run`
- Produces:
```rust
// grid.rs
pub struct GridMirror { pub cols: u16, pub rows: u16, pub cells: Vec<Cell>, pub cursor: Cursor,
                        pub dirty_rows: Vec<u16>, pub exited: bool }
impl GridMirror { pub fn new() -> Self; pub fn apply(&mut self, msg: &ServerMsg); pub fn row(&self, i: u16) -> &[Cell]; }
// input.rs
pub fn key_to_bytes(key: egui::Key, mods: egui::Modifiers) -> Option<Vec<u8>>;
// link.rs
pub enum LinkMode { Socket(String), InProc { shell: Vec<String> } }
pub struct Link { /* rx: Receiver<(ServerMsg, Instant)>, tx: Sender<ClientMsg> */ }
impl Link {
    /// Spawns a reader thread that calls `on_msg` (used for ctx.request_repaint) after queueing each message.
    pub fn open(mode: LinkMode, cols: u16, rows: u16, on_msg: impl Fn() + Send + 'static) -> std::io::Result<Self>;
    pub fn try_recv(&self) -> Option<(ServerMsg, std::time::Instant)>;
    pub fn send(&self, msg: ClientMsg);
}
```
- `GridMirror::apply` records changed row indices in `dirty_rows` (a full snapshot marks all rows dirty). The renderer drains `dirty_rows`.
- **`InProc` mode:** runs the same PTY + `TermCore` + flow-control loop on threads inside the client, passing `ServerMsg` values over channels with **no serialization**. This isolates the IPC + serialization cost. Factor the core loop out of `run.rs` so that both modes share it (`spike_server::run::core_loop(...)`).
- The client acks each `Update` after `apply`, using the frame's seq.

**Steps:**

- [ ] **Step 1: Write the failing grid tests** in `spike/client/tests/grid.rs`:
  - `apply_snapshot_fills_grid`: a 3×2 snapshot sets `cols == 3`, `rows == 2`, and `row(1)` equal to the snapshot's row 1; `dirty_rows == [0,1]`.
  - `apply_update_replaces_only_changed_rows`: after the snapshot, an update changing row 1 replaces row 1; row 0 is unchanged; `dirty_rows` ends with `1`.
  - `apply_snapshot_with_new_size_reallocates`: a 3×2 snapshot, then an `Update` with `cols:5, rows:4` and all rows changed. `cells.len() == 20`, and nothing panics.
  - `exited_sets_flag`.

- [ ] **Step 2: Write the failing input tests** in `spike/client/tests/input.rs`. Each pair is a key, with modifiers where given, and the bytes it must produce:

  | Key | Bytes |
  |---|---|
  | Enter | `b"\r"` |
  | Backspace | `b"\x7f"` |
  | Tab | `b"\t"` |
  | Escape | `b"\x1b"` |
  | ArrowUp, ArrowDown, ArrowRight, ArrowLeft | `b"\x1b[A"`, `b"\x1b[B"`, `b"\x1b[C"`, `b"\x1b[D"` |
  | Ctrl+C | `b"\x03"` |
  | Ctrl+D | `b"\x04"` |
  | Home, End | `b"\x1b[H"`, `b"\x1b[F"` |
  | `Key::A` with no modifiers | `None` (printable text arrives via `Event::Text`) |

- [ ] **Step 3: Run the tests to make sure they fail.** Run `cargo test -p spike_client`. Expected: compile errors.

- [ ] **Step 4: Implement `GridMirror`, `key_to_bytes` and `Link`.** Also refactor `run.rs` to expose `core_loop` (the Task 3 tests must still pass).

- [ ] **Step 5: Run the tests to make sure they pass.** Run `cargo test --workspace`. Expected: all pass, including Task 3's.

- [ ] **Step 6: Commit.**
```bash
git add spike && git commit -m "spike: client grid mirror, input mapping, socket and in-process links"
```

---

### Task 5: wgpu renderer and eframe app

**Files:**
- Create: `spike/client/src/render/mod.rs`, `render/atlas.rs`, `render/shader.wgsl`, `spike/client/src/app.rs`, `spike/client/src/main.rs`

**Interfaces:**
- Consumes: `GridMirror`, `Link`, `key_to_bytes`
- Produces:
```rust
pub struct TermRenderer { /* pipeline, atlas texture, instance buffer, per-row instance cache */ }
impl TermRenderer {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat, font_px: f32) -> Self;
    pub fn cell_size(&self) -> (f32, f32);           // physical px
    /// Rebuild instances for dirty rows only; upload changed buffer ranges.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, grid: &mut GridMirror);
    pub fn paint(&self, pass: &mut wgpu::RenderPass<'static>, viewport_px: [f32; 2]);
}
struct TermPaintCallback; // impl egui_wgpu::CallbackTrait — reads TermRenderer from callback_resources
```

**Renderer:**
- Two instanced draws: background quads (one per cell whose bg differs from the default), then glyph quads (one per non-space cell) sampling an R8 alpha atlas. A separate RGBA region holds color emoji.
- The atlas caches each glyph by `(char, bold, italic)`, rasterized through cosmic-text's `SwashCache` with system font fallback.
- The cursor is a block quad.
- Wide cells span two cell widths; spacer cells emit nothing.
- With `--shape-rows`: shape every dirty row with cosmic-text `Buffer` (ligatures on). Glyph positions then come from shaping instead of the cell grid. This mode exists only to measure shaping cost.

**App (`eframe`):**
- Reactive (no `request_repaint` loop).
- A single `CentralPanel` whose `TermPaintCallback` covers the whole panel, plus a minimal egui top bar with one label, so that egui chrome cost is non-zero and realistic.
- Each frame:
  1. Drain `link.try_recv()` into the grid and ack each one.
  2. Map `Event::Text` to UTF-8 input and `Event::Key` through `key_to_bytes`.
  3. On panel-size change, send `Resize` (cols and rows from `cell_size`).
- The font is the system monospace at 14 px × `pixels_per_point`.

**CLI:**
```
spike-client [--connect NAME | --inproc] [--shape-rows] [--metrics FILE] [-- SHELL ARGS...]
```
`--connect` assumes a running `spike-server`. `--inproc` spawns the shell inside the client.

- [ ] **Step 1: Implement the renderer, app and CLI** as described.

- [ ] **Step 2: Build.** Run `cargo build --release -p spike_client`. Expected: builds with no warnings from `spike_client`.

- [ ] **Step 3: Manual check (socket mode).** In one terminal run `cargo run --release -p spike_server --bin spike-server -- --socket spike`. In another, run `cargo run --release -p spike_client -- --connect spike`. Expected, all verified by eye:
  - The shell prompt appears, and typing and `ls --color` work.
  - `printf '日本 🙂 x\n'` shows `x` correctly aligned after the wide chars, with the emoji in color.
  - `htop` draws correctly.
  - Resizing the window reflows the prompt with no panic.
  - Closing the client and reopening it shows the same shell, with the earlier output on screen.

- [ ] **Step 4: Manual check (in-process mode).** Run `cargo run --release -p spike_client -- --inproc`. Expected: the same behaviour as Step 3.

- [ ] **Step 5: Commit.**
```bash
git add spike/client && git commit -m "spike: wgpu terminal renderer in eframe"
```

---

### Task 6: Metrics, benchmarks and results

**Files:**
- Create: `spike/client/src/metrics.rs`, `spike/bench/throughput.sh`, `spike/bench/idle.sh`, `spike/bench/memory.sh`, `spike/bench/README.md`, `docs/superpowers/spike/2026-12-v0-results.md`
- Modify: `spike/client/src/app.rs`, `spike/client/src/render/mod.rs` (timing hooks)

**Interfaces:**
- Produces:
```rust
pub struct Metrics { /* ring of FrameSample */ }
pub struct FrameSample { pub egui_ui_us: u32, pub render_prepare_us: u32, pub render_paint_cpu_us: u32,
                         pub msg_transit_us: u32, pub key_to_frame_us: Option<u32> }
impl Metrics { pub fn record(&mut self, s: FrameSample); pub fn write_csv(&self, path: &Path) -> io::Result<()>; }
```
- `msg_transit_us`: from the server's send time to when the client applies it. To get this, add `sent_at_us: u64` (monotonic, `CLOCK_MONOTONIC` via `std::time::Instant` offset exchanged in `Hello`) to `ServerMsg::Update`, and bump `PROTO_VERSION` to 2. In-process mode measures the same thing with no serialization.
- `key_to_frame_us`: from the egui key event to the end of the first frame that applied an update received after that key was sent. That's an internal approximation of keystroke-to-screen, excluding display scan-out.
- The CSV is written on exit when `--metrics FILE` is given.

**Benchmark scripts.** Each prints one line of results:
- `throughput.sh TERMINAL_CMD`: generates `spike/target/bench/spike-100mb.txt` (mixed text plus SGR), then runs `hyperfine --runs 5` on `TERMINAL_CMD -e sh -c 'cat FILE'` (for our client, `spike-client --inproc -- sh -c 'cat FILE'`, exiting when the shell exits). Run it for: Alacritty, `spike-client --inproc`, and `spike-client --connect` (with `spike-server` started by the script).
- `idle.sh PID...`: samples CPU % for 60 s with `pidstat -p PID 1 60` and prints the average.
- `memory.sh PID...`: prints RSS (`/proc/PID/status` VmRSS) after a 100 MB cat, and after `seq 1 200000`.
- vtebench: build it from its git repo into `spike/target/bench/` and run it with its default benchmarks against each terminal, following its README.
- **Latency vs. Alacritty:** Typometer doesn't run on native Wayland. Run Alacritty and `spike-client` under XWayland (launch each with `WAYLAND_DISPLAY` unset) and measure both with Typometer. The owner runs this step (it needs the screen). Alongside it, report the internal `key_to_frame_us` median and p99.

- [ ] **Step 1: Prerequisites (owner runs).** In the session, run `! sudo pacman -S --needed alacritty hyperfine sysstat jdk-openjdk`, and download Typometer into `spike/target/bench/`. Expected: `alacritty --version`, `hyperfine --version` and `pidstat -V` all succeed.

- [ ] **Step 2: Implement the metrics hooks and `PROTO_VERSION` 2.** Update Task 1's roundtrip test for the new field. Run `cargo test --workspace`. Expected: all pass.

- [ ] **Step 3: Write the bench scripts and `bench/README.md`.** The README gives the exact run order and the CPU governor note: set `performance`, or record it if that's not possible.

- [ ] **Step 4: Run throughput, idle, memory and vtebench** for Alacritty, `--inproc`, and `--connect`, plus the Task 2 `parse_bench` baseline and a `--shape-rows` run. Expected: numbers for every cell of the results table.

- [ ] **Step 5: Latency session with the owner.** Run Typometer on both terminals, plus the internal `key_to_frame_us`.

- [ ] **Step 6: Write `docs/superpowers/spike/2026-12-v0-results.md`.**
  - A table: metric × {Alacritty, inproc, socket} with the §6 target and pass/fail for each.
  - A breakdown attributing cost to renderer (`render_*_us`), toolkit (`egui_ui_us`, plus idle CPU), and IPC (socket minus inproc throughput, plus `msg_transit_us`).
  - The cost of row shaping (ligatures).
  - Proposed memory budgets (base per process, per terminal).
  - The §10 exit decision, with the reason.

- [ ] **Step 7: Commit.**
```bash
git add spike docs/superpowers/spike && git commit -m "spike: metrics, benchmarks and v0 results"
```

---

## After the spike: version 1 plan sequence (outline only)

Each of these becomes its own plan, written once the spike's decision is in. They're listed in build order, and each one gives a usable increment on Linux:

1. **Server core and protocol:** multiple terminals, the workspace/tab/terminal model (§5.1), the lifecycle rules (§5.2), protocol versioning (§5.3), and session records plus Recently closed on disk.
2. **Client shell:** windows, the tab bar (wrap/scroll), splits, floating terminals, drag to reorder or drag out or merge, the egui menu bar, right-click menus, the command palette, the default keymap, keyboard copy mode, and scrollback search.
3. **Settings, profiles and shell integration:** the TOML settings file with live reload, the §7.9 settings list, profiles (§7.3), and bash/zsh/fish shell-integration scripts (OSC 7/133/633).
4. **Git context and workspaces:** the git context provider, auto workspace per repo, the window mode setting (per-window vs. switcher), the workspace switcher, and the move-to-workspace toast.
5. **Agent subsystem:** OSC 7501 plus fallback heuristics, status states on tabs, the Claude Code adapter (transcript feed, per-process hooks, the consent prompt), and the activity panel.
6. **Overview, tray and notifications:** the Overview window (§7.6), the StatusNotifierItem tray, desktop notifications, and the Recently closed UI.
