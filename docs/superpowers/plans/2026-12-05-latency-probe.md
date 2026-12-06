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
tools/jetty-latency-probe/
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
docs/adr/0013-wayland-latency-probe.md
docs/superpowers/spike/2026-12-v0-results.md   # MODIFY: latency results
```

---

### Task 1: Workspace, crate skeleton, frame diffing

**Files:** create the root `Cargo.toml`, `rust-toolchain.toml`, `tools/jetty-latency-probe/Cargo.toml`, `src/lib.rs` and `src/frame.rs` (unit tests in-module).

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

- [x] **Step 1:** Create the root workspace with the `[workspace.lints]` from standards §2: `clippy::pedantic` warn, `unwrap_used`/`expect_used` warn, `missing_docs` warn, `unsafe_code` forbid. Create the crate with the dependencies from the Tech Stack. Its `lib.rs` declares `pub mod frame;`.
- [x] **Step 2: Write failing tests** in `frame.rs` using a helper `frame(w, h, stride, fill)`:
  - `identical_frames_have_no_diff`: `diff_bbox == None`.
  - `single_pixel_change_gives_1x1_box`: change pixel (5,7) → `Some(Region{x:5,y:7,w:1,h:1})`.
  - `two_changes_give_enclosing_box`: change (2,3) and (10,4) → `Region{x:2,y:3,w:9,h:2}`.
  - `diff_respects_stride_padding`: width 4, stride 32. Changing padding bytes gives `None`; changing pixel (3,1) gives `Region{x:3,y:1,w:1,h:1}`.
  - `region_differs_only_inside_region`: a change at (0,0), checked against region `{x:5,y:5,w:2,h:2}`, gives `false`; against `{x:0,y:0,w:1,h:1}` it gives `true`.
  - `size_mismatch_is_treated_as_change`: `diff_bbox == None` and `region_differs == true`.
  - `region_overlap_and_union`
- [x] **Step 3:** Run `cargo test -p jetty-latency-probe frame`. Expected: compile failure (items missing).
- [x] **Step 4:** Implement it. Compare by rows (`&data[y*stride .. y*stride + w*4]`); within a row, compare 4-byte pixels.
- [x] **Step 5:** Run `cargo test -p jetty-latency-probe` and `cargo clippy -p jetty-latency-probe --all-targets -- -D warnings`. Expected: all pass, no warnings.
- [x] **Step 6:** Commit `feat(latency-probe): workspace, crate skeleton, frame diffing`.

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

- [x] **Step 1: Write failing tests:**
  - `summary_of_known_values`: [10,20,30,40] ms gives n=4, min 10, p50 20, p95 40, max 40, mean 25, stddev ≈11.18 (population).
  - `timeouts_counted_separately`: [Some(10ms), None, Some(30ms)] gives n=2, timeouts=1, mean 20.
  - `all_timeouts_gives_zero_n_and_nan_stats`: n=0, timeouts=2, `mean_ms.is_nan()`.
  - `csv_has_header_and_blank_for_timeout`: the output equals `"sample,latency_ms\n0,10.000\n1,\n"`.
- [x] **Step 2:** Run `cargo test -p latency-probe stats` and see it fail.
- [x] **Step 3:** Implement it. Use nearest-rank `p = sorted[ceil(q·n) − 1]`.
- [x] **Step 4:** Tests and clippy are green.
- [x] **Step 5:** Commit `feat(latency-probe): summary statistics and CSV`.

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

- [x] **Step 1: Write failing tests:**
  - `calibration_finds_typed_region`: the fake flips a 2×3 block at (40,10). The result equals `Region{x:40,y:10,w:2,h:3}`.
  - `calibration_fails_when_nothing_changes`: `delay=None` returns `Err(NothingChanged)`, and the keyboard saw exactly one `Dot` (no further typing).
  - `calibration_rejects_unstable_region`: the change location moves far away between rounds, giving `Err(UnstableRegion)`.
  - `calibration_rejects_large_region`: the change covers 10% of the screen, giving `Err(RegionTooLarge(_))`.
  - `sample_measures_injected_delay`: delay 12 ms with 10 samples gives every entry `Some(d)` with `d == 12ms`.
  - `sample_timeout_is_counted_not_dropped`: the fake drops every 3rd change, so with 9 samples exactly 3 are `None`, and `len == 9`.
  - `noise_outside_region_is_ignored`: noise flips outside the region don't end a sample early (the measured value is still 12 ms).
  - `samples_alternate_dot_and_backspace`: the keyboard log is `[Dot, Backspace, Dot, …]`.
- [x] **Step 2:** Run the tests and see them fail.
- [x] **Step 3:** Implement `probe.rs`, with zero gaps in tests via config (`gap_min = gap_max = 0`).
- [x] **Step 4:** Tests and clippy are green.
- [x] **Step 5:** Commit `feat(latency-probe): calibration and sampling over FrameSource/Keyboard ports`.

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

- [x] **Step 1: Write failing unit tests:**
  - `tap_emits_press_then_release_and_sync`: for `Key::Dot`, the events are `[KEY_DOT value 1, SYN_REPORT, KEY_DOT value 0, SYN_REPORT]`.
  - `token_path_uses_xdg_state_home`: with `XDG_STATE_HOME=/tmp/x` the path is `/tmp/x/latency-probe/restore-token`. Use a scoped env guard.
  - `save_then_load_token_roundtrip`: in a temp dir, check the file mode is `0o600`.
- [x] **Step 2:** Run the tests and see them fail.
- [x] **Step 3:** Implement `keyboard.rs` and `token.rs`.
- [x] **Step 4:** Unit tests are green.
- [x] **Step 5:** Implement `capture.rs`. Add `#[ignore]` tests in `tests/live.rs`:
  - `live_capture_delivers_frames`: opens a `PortalCapture`, gets at least 1 frame within 5 s, `width*height > 0`, `stride >= width*4`. Prints the size and the inter-frame times for 2 s while idle.
  - `live_uinput_device_creates_and_drops`: creates and drops `UinputKeyboard` **without tapping**.
- [x] **Step 6:** Ask the owner to run `cargo test -p jetty-latency-probe --test live -- --ignored --nocapture live_capture`, approve KDE's screen-share prompt (choose the monitor, tick "allow restore"), and check that the test passes. Then rerun it and confirm **no prompt** appears (the restore token works).
- [x] **Step 7:** Commit `feat(latency-probe): uinput keyboard, portal/PipeWire capture, restore token`.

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

- [x] **Step 1: Write failing unit tests:**
  - `preset_names`: `preset("alacritty")` and `preset("spike")` are `Some`, and `preset("nope")` is `None`.
  - `gate_threshold`: `gate_failed(p50_a=10.0, p50_b=27.0, hz=60.0)` is `true`; `(10.0, 26.0, 60.0)` is `false`. Put `pub fn gate_failed(p50_a: f64, p50_b: f64, refresh_hz: f64) -> bool` in `stats.rs`.
- [x] **Step 2:** Run the tests and see them fail.
- [x] **Step 3:** Implement `target.rs`, `gate_failed`, `main.rs` and the spike `--maximized` flag. Add the `ctrlc` dependency (MIT/Apache).
- [x] **Step 4:** Unit tests, clippy, and `cd spike && cargo build --release --workspace` are all green.
- [x] **Step 5:** Live validation with the owner present:
  1. Run `cargo run --release -p jetty-latency-probe -- run --target alacritty --samples 100 --csv target/latency-alacritty.csv`.
  2. Expected: calibration succeeds; 0–5% timeouts; p50 between 0 and 50 ms.
  3. The spread (max − min among samples, excluding the top 5%) is at least half a frame (8 ms at 60 Hz). That shows the random gap decorrelates from vsync.
  4. Record the refresh rate from KDE display settings.
- [x] **Step 6:** Commit `feat(latency-probe): targets, CLI, run/compare`.

---

### Task 6: Gate, ADR, results

**Files:** create `scripts/perf-latency.sh` and `docs/adr/0013-wayland-latency-probe.md`; modify `tests/live.rs`, `docs/superpowers/spike/2026-12-v0-results.md`, `docs/engineering/standards.md` §3 and `CLAUDE.md`.

- [x] **Step 1:** Write `scripts/perf-latency.sh`:
  - builds the spike and the probe in release mode;
  - runs `latency-probe compare alacritty spike --gate --refresh-hz "${REFRESH_HZ:-60}"`;
  - exits with the probe's exit code.
- [x] **Step 2:** Add `#[ignore] live_gate_spike_vs_alacritty` to `tests/live.rs`. It runs the compare logic as a library call (expose `pub fn compare(...) -> Result<CompareReport, ...>` from `lib.rs`, moving the logic out of `main.rs` if needed) and asserts `!gate_failed(..)`.
- [x] **Step 3:** With the owner present, run `scripts/perf-latency.sh` (4 blocks × 50 samples). Record both summaries and Δp50.
- [x] **Step 4:** Update the results doc:
  - fill in the latency row (pass or fail against one frame);
  - update the decision. If it passes, ADR-0002 and ADR-0009 latency are confirmed; flip their status lines.
- [x] **Step 5:** Write ADR-0013 ("Wayland latency probe as the latency gate"):
  - context: Typometer failed on Plasma Wayland;
  - decision: the probe design;
  - consequences: a portal approval once per machine; it measures up to compositing; opt-in, not in CI.
- [x] **Step 6:** Update standards §3 to make the latency gate a required pre-merge check for plans touching `render`, `ui`, `server` or `protocol` (`scripts/perf-latency.sh`). Update the `CLAUDE.md` status.
- [x] **Step 7:** Commit `docs: latency gate results, ADR-0013` (plus `test(latency-probe): live gate`). (ADR-0013 and the live gate test are committed; the results commit follows Step 4.)

---

## Deviations (recorded during execution)

Every change from the plan text made by a controller ruling, in order. Each line says what changed and why.

- **R1, calibration stops at the first silent round:** a round that sees no change ends calibration at once with no further key, not even Backspace, instead of finishing the rounds first. The `.` may have gone to an unknown window (spec: "stops typing immediately").
- **R2, pacing sleeps:** the probe paces its random gap and settle time with `thread::sleep`. That is pacing, not synchronization (standards §3); tests set both to zero.
- **R3, cancel hook:** `ProbeConfig.cancel` (`Option<Arc<AtomicBool>>`) and `ProbeError::Cancelled` were added in Task 3, checked before every sample and calibration round, so Task 5's Ctrl-C handler needed no interface change.
- **R4, testable token path:** `token.rs` has pure `token_path_from`, `load_token_from` and `save_token_at`, which the tests use; `token_path`, `load_token` and `save_token` delegate. Changing environment variables in tests is `unsafe` in edition 2024, and `unsafe` is forbidden.
- **R5, orchestration in the library:** run and compare live in a library module (generic over the ports and the target), not in `main.rs`, so the Task 6 live gate test reuses them. `main.rs` only parses, wires and prints.
- **R6, dependencies when first used:** each dependency was added by the task that first uses it, not all in Task 1, so each commit justifies its own. Task 1 also added `/target/` to `.gitignore`.
- **R7, channels:** `crossbeam-channel` for the capture thread (standards §1.4), where the plan allowed either it or std.
- **R8, arrival timestamps:** frames are stamped `Instant::now()` on arrival. PipeWire's presentation timestamp is a documented follow-up: the delivery delay is the same for both targets, so comparisons stay fair.
- **R9, live steps batched:** the owner-present steps ran in two sessions: Task 4 Step 6 and Task 5 Step 5 on 2026-12-05 (the first `compare` attempts failed calibration, FR8), Task 6 Step 3 on 2026-12-06 after the fix wave; live runs use Alacritty from `PATH` when the bundled build is absent.
- **R10, rebase:** the branch was rebased onto master after Task 1, at the owner's request.
- **Task 1, malformed frames:** a frame whose stride or data length can't hold its size is treated like a size mismatch (`diff_bbox` gives `None`, `region_differs` gives `true`) instead of panicking.
- **Task 2, integer percentile rank:** nearest-rank uses integer `div_ceil`, since `ceil(0.95 * 20.0)` is 20 in floating point (rank 19 is right).
- **Task 3, quiet check:** after the rounds, calibration watches the region for `settle` without typing and fails if it changes. Without it a fixed-position animation that changes first in every round passes as stable. The fake source gained a timer-driven noise mode for the test.
- **Task 4, `FrameSource` contract:** `next_frame` never returns a frame twice, but `current` may return a copy of the newest frame (old `captured_at`) on an idle screen, as KWin sends no frames while nothing changes.
- **Task 4, uncapped frame rate:** the EnumFormat offers a variable frame rate (0/1) and a max frame rate range up to 1000/1, instead of a fixed 60/1 that could throttle capture on high-refresh monitors.
- **Task 5, setup order and targets:** capture opens first, then the keyboard, then the target, then the settle wait (which also covers uinput warm-up), then calibration and sampling. Sample counts round up to even, so no `.` is left behind. Targets disable cursor blink (Alacritty's `cursor.style.blinking`; the plan named no key), since a blinking cursor fails the quiet check. Preset binaries are found from `CARGO_MANIFEST_DIR/../..`. Cancel exits 130, errors exit 2. `--blocks` counts blocks per terminal. Children get their own process group (killed with `rustix`).
- **Task 5, module name:** the orchestration module is `measure.rs` (`MeasureOptions`, `MeasureError`), not `session.rs`, since "session" means something else in ADR-0006.
- **Task 5, unresponsive target:** sampling stops with `ProbeError::TargetUnresponsive` after 5 timeouts in a row (`ProbeConfig.max_consecutive_timeouts`). A target that crashed or lost focus otherwise got keys for about two minutes.
- **Task 5, termination signals:** `ctrlc`'s `termination` feature, so SIGTERM and SIGHUP clean up like Ctrl-C.
- **Task 6, split:** Steps 1, 2, 5 and 6 were done before the live session, with ADR-0013 as Proposed; Steps 3 and 4 (gate run and results, ADR status flips) follow the owner's live run.
- **Final review FR1, timeouts in the gate:** the gate median ranks timeouts as +infinity, and the gate fails if more than 5% of a terminal's samples time out. Excluding timeouts let a target that missed 20–40% of its keys pass, with a median biased down. The 5% check applies to both terminals, not only B: a baseline with many timeouts gets a higher median, which would make B pass more easily.
- **FR2, gate target:** `scripts/perf-latency.sh` measures B = `${LATENCY_TARGET:-spike}`. Standards §3 and ADR-0013 say the gate only means something for v1 plans once `apps/client` has a probe preset, which must then be B; `term` and `pty` joined the trigger list.
- **FR3, plausibility checks:** `compare --gate` and the live gate test refuse PASS if either terminal's median is outside (0, 3 frames] or its spread (p95 − min) is under half a frame (spec validation); `live_alacritty_is_plausible` checks Alacritty alone. The checks live in the new `gate` module.
- **FR4, liveness guard:** `Probe::sample_while` checks a liveness guard right before each key and stops with `ProbeError::TargetGone`, reported as `MeasureError::TargetExited`. A target closed mid-run (for example by Ctrl-C in its window) let up to 5 keys go to the next focused window.
- **FR5, this section:** deviations had been recorded only in the git-ignored execution ledger (standards §4).
- **FR6, refresh rate:** the probe prints the capture's negotiated max frame rate, and `compare` warns when `--refresh-hz` differs from it by more than 5%. The 60 Hz default stays until a live run shows the negotiated value is trustworthy.
- **FR7, tools in the standards:** standards §1.2 and §2 cover `tools/`: lib + bin crates outside the product layering, whose `main.rs` is a composition root with the `apps/*` allowances (`anyhow`, `println!`).
- **FR8, calibration retry:** after the owner's live compare failed twice at calibration, the unstable-region error was split into `RoundsDisagree` (lists the boxes) and `ChangedWithoutTyping` (names the region), and each block retries calibration up to 3 times, only when the target reacted to every key (those two or `RegionTooLarge`), never after `NothingChanged` or a cancel.
- **Final review, minor fixes:** `Launch`/`Alive` are implemented in `target.rs` (dependencies point inward); a frame stamped before the key replaces the reference frame instead of counting as a 0 ms sample; `run` and `compare` print the resolved Alacritty binary and its `--version`; ADR-0013 attributes the Typometer mention to ADR-0009 only.
- **ADR number at merge:** written as ADR-0010; renumbered to ADR-0011 when `main` took ADR-0010 for the project name, then to ADR-0013 when `main` took ADR-0011 (server threading) and ADR-0012 (push protocol) (`docs/rules/process/specs-and-plans.md`: ADRs take the next free number at merge time).
- **Crate name and workspace at merge:** the package is `jetty-latency-probe` in `tools/jetty-latency-probe/` (library `jetty_latency_probe`), following `main`'s tool convention (`tools/jetty-drainbench`); the binary keeps the name `latency-probe` through `[[bin]]`, so `scripts/perf-latency.sh` and the commands in the docs still run `target/release/latency-probe`, and builds and tests use `-p jetty-latency-probe`. The root workspace is `main`'s (`members = ["crates/*", "apps/*", "tools/*"]`); this branch only adds its dependencies to it.

## Results (closing gate, 2026-12-06)

`REFRESH_HZ=120 scripts/perf-latency.sh` on KDE Plasma Wayland, 2880x1800 @ 120 Hz: **PASS**. Alacritty 0.17.0 p50 7.9 ms, spike (socket) p50 11.1 ms, Δp50 +3.2 ms < one frame (8.3 ms); n=200 each, 0 timeouts, 8/8 calibrations first try. Full numbers: `docs/superpowers/spike/2026-12-v0-results.md`; decision: ADR-0013.
