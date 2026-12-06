# Latency Probe Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** a Wayland-native tool that measures how long it takes from a keystroke to a terminal's frame being composited, and an opt-in performance gate that compares our terminal with Alacritty.

**Architecture:** the measurement logic (calibration, sampling, statistics) is pure and depends on two ports, `FrameSource` and `Keyboard`, so it is unit-tested with fakes. Two thin adapters implement the ports for real: the xdg-desktop-portal ScreenCast plus PipeWire for frames, and `/dev/uinput` for keys. `main` is the composition root: it launches the target, wires the adapters together and prints a report.

**Tech Stack:** Rust 1.100 (edition 2024); `ashpd` 0.14 (features `async-io`, `screencast`, no defaults); `futures-lite` (`block_on`); `pipewire` 0.10; `evdev` 0.13; `clap` 4 (derive); `thiserror` 2; `anyhow` 1; `rand` 0.9.

**Spec:** `docs/superpowers/specs/2026-12-05-latency-probe-design.md` (parent: `2026-12-04-agent-terminal-design.md` §6)

## Global Constraints

- `docs/engineering/standards.md` applies **in full**, including layering, typed errors, no `unwrap`/`expect` outside tests (except documented invariants), lints, rustdoc on public items, and conventional commits scoped `latency-probe`.
- The crate lives at `tools/latency-probe` in a **new root cargo workspace**: `members = ["tools/*"]`, `exclude = ["spike"]`. The workspace sets `[workspace.package]` license `MIT OR Apache-2.0`, edition 2024, plus `[workspace.lints]` per standards §2.
- The **library** (`src/lib.rs` and its modules) uses `thiserror`. `anyhow` is allowed only in `src/main.rs` and in tests.
- **Restore token** path: `$XDG_STATE_HOME/latency-probe/restore-token`, falling back to `~/.local/state/...`.
- **Defaults:**
  - 200 samples
  - random gap 50–150 ms
  - per-sample timeout 500 ms
  - calibration repeated 3×; the region must be under 5% of the screen and the boxes must overlap
- **Gate:** fail if the spike's median is more than **one frame** above Alacritty's. One frame is `1000 / refresh_hz` ms, with `--refresh-hz` defaulting to 60 (16.7 ms).
- **Safety:**
  - type only `.` and Backspace;
  - type nothing beyond calibration until calibration has succeeded;
  - destroy the virtual keyboard on exit, including on Ctrl-C;
  - timeouts are counted and reported, never dropped.
- **Measurement scope:** key injection to the composited frame arriving in our process. Scan-out isn't included (spec non-goal).

## Review Focus

1. **Something else on screen changes during calibration** (clock, notification, blinking cursor). Calibration must reject an unstable or large region rather than measure garbage → Task 3 tests `calibration_rejects_unstable_region` and `calibration_rejects_large_region`.
2. **A frame arrives late or never** (the compositor skips an unchanged frame, or the target hangs). The sample times out and is counted, the probe continues, and the report shows the timeout count → Task 3 test `sample_timeout_is_counted_not_dropped`.
3. **Frame stride is wider than width × 4** (row padding in PipeWire buffers). Diffs must respect the stride → Task 1 test `diff_respects_stride_padding`.
4. **The target window never gets focus, so typing goes nowhere.** Calibration finds no change and the probe stops typing with a clear error → Task 3 test `calibration_fails_when_nothing_changes`.
5. **Ctrl-C mid-run.** The virtual keyboard is released and no key is left held down. `Keyboard::tap` always sends press and release as one unit → Task 4 test `tap_emits_press_then_release_and_sync` (event sequence check on the event builder).

---

## File Structure

```
Cargo.toml                         # NEW root workspace
rust-toolchain.toml                # NEW: channel = "1.100"
tools/latency-probe/
  Cargo.toml
  src/lib.rs                       # module list + re-exports
  src/frame.rs                     # Frame, Region, diff_bbox, region_differs
  src/stats.rs                     # Summary, summarize, write_csv
  src/probe.rs                     # ports FrameSource/Keyboard, Probe::{calibrate, sample}, ProbeError
  src/keyboard.rs                  # UinputKeyboard (evdev) + pure event builder
  src/capture.rs                   # PortalCapture: ashpd session + PipeWire thread → FrameSource
  src/token.rs                     # restore-token path/load/save
  src/target.rs                    # Target presets + spawn/kill
  src/main.rs                      # CLI (clap), composition root, report, compare
  tests/live.rs                    # #[ignore] session-dependent smoke + gate tests
scripts/perf-latency.sh            # gate: compare alacritty spike
spike/client/src/main.rs           # MODIFY: --maximized flag
docs/adr/0010-wayland-latency-probe.md
docs/superpowers/spike/2026-12-v0-results.md   # MODIFY: latency results
```

---

### Task 1: Workspace, crate skeleton, frame diffing

**Files:** create the root `Cargo.toml`, `rust-toolchain.toml`, `tools/latency-probe/Cargo.toml`, `src/lib.rs` and `src/frame.rs` (unit tests in-module).

**Interfaces (Produces):**
```rust
/// One captured frame, 4 bytes per pixel (BGRx or RGBx; only equality matters).
pub struct Frame { pub width: u32, pub height: u32, pub stride: u32, pub data: Vec<u8>, pub captured_at: std::time::Instant }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region { pub x: u32, pub y: u32, pub w: u32, pub h: u32 }
impl Region { pub fn area(&self) -> u64; pub fn overlaps(&self, other: &Region) -> bool; pub fn union(&self, other: &Region) -> Region; }
/// Bounding box of pixels that differ; None if identical or sizes differ.
pub fn diff_bbox(a: &Frame, b: &Frame) -> Option<Region>;
/// True if any pixel inside `r` differs (sizes must match, else true).
pub fn region_differs(a: &Frame, b: &Frame, r: Region) -> bool;
```

- [ ] **Step 1:** Create the root workspace with the `[workspace.lints]` from standards §2: `clippy::pedantic` warn, `unwrap_used`/`expect_used` warn, `missing_docs` warn, `unsafe_code` forbid. Create the crate with the dependencies from the Tech Stack. Its `lib.rs` declares `pub mod frame;`.
- [ ] **Step 2: Write failing tests** in `frame.rs` using a helper `frame(w, h, stride, fill)`:
  - `identical_frames_have_no_diff`: `diff_bbox == None`.
  - `single_pixel_change_gives_1x1_box`: change pixel (5,7) → `Some(Region{x:5,y:7,w:1,h:1})`.
  - `two_changes_give_enclosing_box`: change (2,3) and (10,4) → `Region{x:2,y:3,w:9,h:2}`.
  - `diff_respects_stride_padding`: width 4, stride 32. Changing padding bytes gives `None`; changing pixel (3,1) gives `Region{x:3,y:1,w:1,h:1}`.
  - `region_differs_only_inside_region`: a change at (0,0), checked against region `{x:5,y:5,w:2,h:2}`, gives `false`; against `{x:0,y:0,w:1,h:1}` it gives `true`.
  - `size_mismatch_is_treated_as_change`: `diff_bbox == None` and `region_differs == true`.
  - `region_overlap_and_union`
- [ ] **Step 3:** Run `cargo test -p latency-probe frame`. Expected: compile failure (items missing).
- [ ] **Step 4:** Implement it. Compare by rows (`&data[y*stride .. y*stride + w*4]`); within a row, compare 4-byte pixels.
- [ ] **Step 5:** Run `cargo test -p latency-probe` and `cargo clippy -p latency-probe --all-targets -- -D warnings`. Expected: all pass, no warnings.
- [ ] **Step 6:** Commit `feat(latency-probe): workspace, crate skeleton, frame diffing`.

---

### Task 2: Statistics and CSV

**Files:** create `src/stats.rs`.

**Interfaces (Produces):**
```rust
#[derive(Debug, Clone, PartialEq)]
pub struct Summary { pub n: usize, pub timeouts: usize, pub min_ms: f64, pub p50_ms: f64, pub p95_ms: f64, pub max_ms: f64, pub mean_ms: f64, pub stddev_ms: f64 }
/// `samples`: Some(latency) or None for a timeout. Percentiles use nearest-rank on the successful samples.
pub fn summarize(samples: &[Option<std::time::Duration>]) -> Summary;
pub fn write_csv(w: &mut impl std::io::Write, samples: &[Option<std::time::Duration>]) -> std::io::Result<()>; // header "sample,latency_ms", empty field for timeouts
```

- [ ] **Step 1: Write failing tests:**
  - `summary_of_known_values`: [10,20,30,40] ms gives n=4, min 10, p50 20, p95 40, max 40, mean 25, stddev ≈11.18 (population).
  - `timeouts_counted_separately`: [Some(10ms), None, Some(30ms)] gives n=2, timeouts=1, mean 20.
  - `all_timeouts_gives_zero_n_and_nan_stats`: n=0, timeouts=2, `mean_ms.is_nan()`.
  - `csv_has_header_and_blank_for_timeout`: the output equals `"sample,latency_ms\n0,10.000\n1,\n"`.
- [ ] **Step 2:** Run `cargo test -p latency-probe stats` and see it fail.
- [ ] **Step 3:** Implement it. Use nearest-rank `p = sorted[ceil(q·n) − 1]`.
- [ ] **Step 4:** Tests and clippy are green.
- [ ] **Step 5:** Commit `feat(latency-probe): summary statistics and CSV`.

---

### Task 3: Probe algorithm against ports (fakes)

**Files:** create `src/probe.rs`; its tests are in-module, with a fake source and keyboard in `#[cfg(test)] mod fakes`.

**Interfaces (Produces):**
```rust
pub trait FrameSource {
    /// Blocks up to `timeout` for a frame newer than any previously returned. Ok(None) on timeout.
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<Frame>, ProbeError>;
    /// Discards queued frames and returns the most recent one (waits up to `timeout` if none yet).
    fn current(&mut self, timeout: Duration) -> Result<Frame, ProbeError>;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Key { Dot, Backspace }
pub trait Keyboard {
    /// Press + release + sync as one unit; returns the instant just before the press was written.
    fn tap(&mut self, key: Key) -> Result<Instant, ProbeError>;
}
#[derive(Debug, Clone)]
pub struct ProbeConfig { pub samples: usize, pub gap_min: Duration, pub gap_max: Duration, pub timeout: Duration, pub calibration_rounds: usize, pub max_region_fraction: f64, pub settle: Duration }
impl Default for ProbeConfig { /* 200, 50ms, 150ms, 500ms, 3, 0.05, 300ms */ }
#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error("calibration: typing produced no visible change; is the target window focused?")] NothingChanged,
    #[error("calibration: changed region is unstable across rounds; something else on screen is changing")] UnstableRegion,
    #[error("calibration: changed region covers {0:.1}% of the screen (max 5%)")] RegionTooLarge(f64),
    #[error("frame source: {0}")] Source(String),
    #[error("keyboard: {0}")] Keyboard(String),
}
pub struct Probe<'a, S: FrameSource, K: Keyboard> { pub source: &'a mut S, pub keyboard: &'a mut K, pub config: ProbeConfig }
impl<S: FrameSource, K: Keyboard> Probe<'_, S, K> {
    pub fn calibrate(&mut self) -> Result<Region, ProbeError>;
    /// Alternates Dot/Backspace; returns one entry per sample (None = timeout).
    pub fn sample(&mut self, region: Region, rng: &mut impl rand::Rng) -> Result<Vec<Option<Duration>>, ProbeError>;
}
```

**Algorithms:**
- **Calibrate:**
  1. Repeat `calibration_rounds` times: wait `settle`; take `before = current()`; `tap(Dot)`; wait for the first `next_frame` within `timeout` where `diff_bbox(before, f)` is `Some`; record that box; `tap(Backspace)` and drain frames for `settle`.
  2. If any round saw no change, return `NothingChanged`. If any two boxes don't overlap, return `UnstableRegion`.
  3. Take the union of the boxes. If `area / screen area > max_region_fraction`, return `RegionTooLarge`.
  4. Return the union.
- **Sample, for each i:**
  1. Wait a uniform gap in [gap_min, gap_max].
  2. `before = current()`; `t0 = tap(key_i)`.
  3. Loop on `next_frame(remaining)` until `region_differs(before, f, region)`. Push `f.captured_at − t0`, or `None` after `timeout`.
  4. After a timeout, take a fresh `current()` before the next sample.

**Fakes:** a `FakeScreen` shared via `Rc<RefCell>` between `FakeSource` and `FakeKeyboard`. A tap schedules a changed frame (a pixel flip at a fixed spot) after a configured `delay`, or never if `delay` is `None`. Optionally, a "noise" pixel elsewhere flips on alternate calls. `captured_at` is set to `t0 + delay`, so no real sleeping is needed beyond the `next_frame` simulation.

- [ ] **Step 1: Write failing tests:**
  - `calibration_finds_typed_region`: the fake flips a 2×3 block at (40,10). The result equals `Region{x:40,y:10,w:2,h:3}`.
  - `calibration_fails_when_nothing_changes`: `delay=None` returns `Err(NothingChanged)`, and the keyboard saw exactly one `Dot` (no further typing).
  - `calibration_rejects_unstable_region`: the change location moves far away between rounds, giving `Err(UnstableRegion)`.
  - `calibration_rejects_large_region`: the change covers 10% of the screen, giving `Err(RegionTooLarge(_))`.
  - `sample_measures_injected_delay`: delay 12 ms with 10 samples gives every entry `Some(d)` with `d == 12ms`.
  - `sample_timeout_is_counted_not_dropped`: the fake drops every 3rd change, so with 9 samples exactly 3 are `None`, and `len == 9`.
  - `noise_outside_region_is_ignored`: noise flips outside the region don't end a sample early (the measured value is still 12 ms).
  - `samples_alternate_dot_and_backspace`: the keyboard log is `[Dot, Backspace, Dot, …]`.
- [ ] **Step 2:** Run the tests and see them fail.
- [ ] **Step 3:** Implement `probe.rs`, with zero gaps in tests via config (`gap_min = gap_max = 0`).
- [ ] **Step 4:** Tests and clippy are green.
- [ ] **Step 5:** Commit `feat(latency-probe): calibration and sampling over FrameSource/Keyboard ports`.

---

### Task 4: Adapters — uinput keyboard, portal capture, restore token

**Files:** create `src/keyboard.rs`, `src/capture.rs`, `src/token.rs`, and `tests/live.rs` (the first `#[ignore]` tests).

**Interfaces (Produces):**
```rust
// keyboard.rs
pub fn tap_events(key: Key) -> [evdev::InputEvent; 4]; // press, SYN, release, SYN (pure, testable)
pub struct UinputKeyboard { /* evdev::uinput::VirtualDevice */ }
impl UinputKeyboard { pub fn new() -> Result<Self, ProbeError>; } // registers KEY_DOT, KEY_BACKSPACE; name "latency-probe"
impl Keyboard for UinputKeyboard
// token.rs
pub fn token_path() -> std::path::PathBuf;
pub fn load_token() -> Option<String>;
pub fn save_token(token: &str) -> std::io::Result<()>; // creates dir 0700, file 0600
// capture.rs
pub struct PortalCapture { /* rx: crossbeam/std mpsc Receiver<Frame>, thread handle, quit sender */ }
impl PortalCapture { pub fn open() -> Result<Self, ProbeError>; pub fn screen_size(&self) -> (u32, u32); }
impl FrameSource for PortalCapture
impl Drop for PortalCapture // stops the PipeWire loop and joins
```

**Capture approach:**
1. In a `block_on` call (`futures-lite`):
   - `Screencast::new()` → `create_session` → `select_sources` with `SourceType::MONITOR`, `CursorMode::HIDDEN`, `PersistMode::ExplicitlyRevoked` and the saved restore token;
   - `start`; save the returned `restore_token`;
   - `open_pipe_wire_remote` → `OwnedFd`.
2. Spawn a thread that runs `pw::init`, `MainLoopRc`, `ContextRc::connect_fd_rc(fd)` and `StreamBox`:
   - connect `Direction::Input` to the stream's `pipe_wire_node_id`, with flags `AUTOCONNECT | MAP_BUFFERS`;
   - offer EnumFormat `Raw` with `VideoFormat` choice {BGRx, BGRA, RGBx, RGBA};
   - in `process`, dequeue the buffer, take `datas[0]`, copy `chunk().size()` bytes with `chunk().stride()` into a `Frame` with `captured_at = Instant::now()`, and send it on a bounded(4) channel, dropping the frame if the channel is full.
   - On a `quit` message (via a `pw::channel`), call `mainloop.quit()`.
3. `next_frame` is `recv_timeout`; `current` drains with `try_recv`, then returns the last frame (or waits).
4. If buffers arrive as DmaBuf with no mapping (`data.data()` is `None`), return `ProbeError::Source("compositor offered only DMA-BUF frames; shared-memory capture unavailable")`.

- [ ] **Step 1: Write failing unit tests:**
  - `tap_emits_press_then_release_and_sync`: for `Key::Dot`, the events are `[KEY_DOT value 1, SYN_REPORT, KEY_DOT value 0, SYN_REPORT]`.
  - `token_path_uses_xdg_state_home`: with `XDG_STATE_HOME=/tmp/x` the path is `/tmp/x/latency-probe/restore-token`. Use a scoped env guard.
  - `save_then_load_token_roundtrip`: in a temp dir, check the file mode is `0o600`.
- [ ] **Step 2:** Run the tests and see them fail.
- [ ] **Step 3:** Implement `keyboard.rs` and `token.rs`.
- [ ] **Step 4:** Unit tests are green.
- [ ] **Step 5:** Implement `capture.rs`. Add `#[ignore]` tests in `tests/live.rs`:
  - `live_capture_delivers_frames`: opens a `PortalCapture`, gets at least 1 frame within 5 s, `width*height > 0`, `stride >= width*4`. Prints the size and the inter-frame times for 2 s while idle.
  - `live_uinput_device_creates_and_drops`: creates and drops `UinputKeyboard` **without tapping**.
- [ ] **Step 6:** Ask the owner to run `cargo test -p latency-probe --test live -- --ignored --nocapture live_capture`, approve KDE's screen-share prompt (choose the monitor, tick "allow restore"), and check that the test passes. Then rerun it and confirm **no prompt** appears (the restore token works).
- [ ] **Step 7:** Commit `feat(latency-probe): uinput keyboard, portal/PipeWire capture, restore token`.

---

### Task 5: Targets, CLI, first real measurement

**Files:** create `src/target.rs` and `src/main.rs`; modify `spike/client/src/main.rs` to add a `--maximized` flag (`ViewportBuilder::with_maximized(true)`).

**Interfaces (Produces):**
```rust
// target.rs
pub enum Target { Alacritty { bin: PathBuf }, Spike { server: PathBuf, client: PathBuf }, Command(String) }
impl Target {
    pub fn preset(name: &str, repo_root: &Path) -> Option<Target>; // "alacritty" → spike/target/bench/tools/bin/alacritty if present else PATH; "spike" → spike/target/release/{spike-server,spike_client}
    pub fn spawn(&self, maximized: bool) -> std::io::Result<Running>; // all run `cat > /dev/null` (shell: sh -c 'clear; exec cat > /dev/null')
}
pub struct Running { /* children */ } impl Drop for Running // kill + wait all children
// main.rs (clap)
// latency-probe run --target <alacritty|spike> | --cmd "<cmd>" [--samples N] [--csv FILE] [--no-maximize] [--settle-ms 1500]
// latency-probe compare <A> <B> [--blocks 4] [--samples-per-block 50] [--refresh-hz 60] [--gate]
```

**Behavior:**
- `run`:
  1. Open capture **first**, so any prompt appears before the target window takes focus.
  2. Spawn the target; wait `--settle-ms` (default 1500) for it to map and take focus.
  3. Calibrate, sample, print the summary, write the CSV.
  4. Drop the target and the keyboard.
- `compare`:
  - Alternate A, B, A, B… in `--blocks` blocks of `--samples-per-block`, with a fresh spawn and calibration for each block.
  - Print each target's summary and `Δp50 = p50(B) − p50(A)`.
  - With `--gate`, exit with code 1 if `Δp50 > 1000/refresh_hz` ms.
- **Ctrl-C:** install a handler (the `ctrlc` crate) that sets a flag. The sampling loop checks it between samples and stops cleanly, so drop order releases the device and kills the children.
- Print the measurement scope line once: "measures key injection → composited frame received; excludes display scan-out".

- [ ] **Step 1: Write failing unit tests:**
  - `preset_names`: `preset("alacritty")` and `preset("spike")` are `Some`, and `preset("nope")` is `None`.
  - `gate_threshold`: `gate_failed(p50_a=10.0, p50_b=27.0, hz=60.0)` is `true`; `(10.0, 26.0, 60.0)` is `false`. Put `pub fn gate_failed(p50_a: f64, p50_b: f64, refresh_hz: f64) -> bool` in `stats.rs`.
- [ ] **Step 2:** Run the tests and see them fail.
- [ ] **Step 3:** Implement `target.rs`, `gate_failed`, `main.rs` and the spike `--maximized` flag. Add the `ctrlc` dependency (MIT/Apache).
- [ ] **Step 4:** Unit tests, clippy, and `cd spike && cargo build --release --workspace` are all green.
- [ ] **Step 5:** Live validation with the owner present:
  1. Run `cargo run --release -p latency-probe -- run --target alacritty --samples 100 --csv target/latency-alacritty.csv`.
  2. Expected: calibration succeeds; 0–5% timeouts; p50 between 0 and 50 ms.
  3. The spread (max − min among samples, excluding the top 5%) is at least half a frame (8 ms at 60 Hz). That shows the random gap decorrelates from vsync.
  4. Record the refresh rate from KDE display settings.
- [ ] **Step 6:** Commit `feat(latency-probe): targets, CLI, run/compare`.

---

### Task 6: Gate, ADR, results

**Files:** create `scripts/perf-latency.sh` and `docs/adr/0010-wayland-latency-probe.md`; modify `tests/live.rs`, `docs/superpowers/spike/2026-12-v0-results.md`, `docs/engineering/standards.md` §3 and `CLAUDE.md`.

- [ ] **Step 1:** Write `scripts/perf-latency.sh`:
  - builds the spike and the probe in release mode;
  - runs `latency-probe compare alacritty spike --gate --refresh-hz "${REFRESH_HZ:-60}"`;
  - exits with the probe's exit code.
- [ ] **Step 2:** Add `#[ignore] live_gate_spike_vs_alacritty` to `tests/live.rs`. It runs the compare logic as a library call (expose `pub fn compare(...) -> Result<CompareReport, ...>` from `lib.rs`, moving the logic out of `main.rs` if needed) and asserts `!gate_failed(..)`.
- [ ] **Step 3:** With the owner present, run `scripts/perf-latency.sh` (4 blocks × 50 samples). Record both summaries and Δp50.
- [ ] **Step 4:** Update the results doc:
  - fill in the latency row (pass or fail against one frame);
  - update the decision. If it passes, ADR-0002 and ADR-0009 latency are confirmed; flip their status lines.
- [ ] **Step 5:** Write ADR-0010 ("Wayland latency probe as the latency gate"):
  - context: Typometer failed on Plasma Wayland;
  - decision: the probe design;
  - consequences: a portal approval once per machine; it measures up to compositing; opt-in, not in CI.
- [ ] **Step 6:** Update standards §3 to make the latency gate a required pre-merge check for plans touching `render`, `ui`, `server` or `protocol` (`scripts/perf-latency.sh`). Update the `CLAUDE.md` status.
- [ ] **Step 7:** Commit `docs: latency gate results, ADR-0010` (plus `test(latency-probe): live gate`).
