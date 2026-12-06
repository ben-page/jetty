# Latency Probe — Design

Date: 2026-12-05 · Status: Approved by owner · Parent spec: `2026-12-04-agent-terminal-design.md` §6

## Why
Spec §6 requires keystroke-to-screen latency on par with Alacritty, within about one frame. Typometer doesn't work on KDE Plasma Wayland: injected keys never reached the target, even after the permission prompt was approved. The owner wants an automated, repeatable measurement that becomes part of the test suite as a performance gate, rather than a manual method like phone video.

## Goals / non-goals
- **Goal:** measure keystroke→composited-frame latency for any terminal command on Wayland (KDE first), and compare terminals fairly.
- **Goal:** a repeatable, opt-in performance gate (`cargo test -- --ignored` plus a script).
- **Non-goal:** absolute keystroke-to-photon latency. Monitor scan-out and pixel response aren't measured; they're the same for every terminal, so comparisons stay fair.
- **Non-goal:** CI. The probe needs a graphical session and a one-time portal approval.

## Approaches considered
- **Chosen: our own probe.** Keys injected through `/dev/uinput`; screen observed through the xdg-desktop-portal ScreenCast plus PipeWire. Software-only, reusable as a gate, about 1 ms timing on the mean.
- Phone slow-motion video: true end-to-end, but manual. Rejected by the owner.
- Typometer in an X11 session: measures the X11 path, not the Wayland path the owner uses.
- Hardware light sensor: overkill for now.
- Keyspeed (GNOME): measures event delivery to its own window, not a terminal's rendering.

## Design
- **Location:** `tools/latency-probe`, a binary plus library crate in a new root cargo workspace (`members = ["tools/*"]`). Engineering standards apply in full. `spike/` stays its own workspace.
- **Launch:**
  - `--target <name>` uses built-in presets for `alacritty` and `spike` (server plus client over the socket). `--cmd "<shell command>"` runs any command.
  - The target opens **maximized** (with `--no-maximize` to turn that off) and runs `cat > /dev/null`, so typed characters echo and are discarded.
- **Capture:**
  - Uses the xdg-desktop-portal ScreenCast (`ashpd`) on the monitor, with `persist_mode = ExplicitlyRevoked`.
  - The restore token is stored in `$XDG_STATE_HOME/latency-probe/restore-token`, so only the first run prompts.
  - Frames arrive over PipeWire (`pipewire` crate), negotiated as shared memory (MemFd/MemPtr) in BGRx/RGBx.
  - Each frame is timestamped with `CLOCK_MONOTONIC` on arrival; PipeWire's presentation timestamp is used if present and on the same clock.
- **Input:**
  - A virtual keyboard through `/dev/uinput` (`evdev` crate). The owner's user already has an ACL granting write access.
  - Injection time is taken with `CLOCK_MONOTONIC` just before the write.
- **Calibration:**
  - After a settle delay, type `.` and find the bounding box of changed pixels between the frames before and after, then press Backspace.
  - Repeat 3 times. The region must be stable (overlapping boxes) and small (less than 5% of the screen). Otherwise abort with a clear error, for example "something else is changing on screen".
- **Sampling:**
  - N samples (default 200), alternating `.` and Backspace, with a uniform random gap of 50–150 ms.
  - Latency = time from injection to the first frame whose watched region differs from the region at injection time.
  - Per-sample timeout 500 ms. A sample that times out is counted and reported, never silently dropped.
- **Output:**
  - Summary statistics: n, timeouts, min, p50, p95, max, mean, standard deviation.
  - Optional CSV of every sample (`--csv FILE`).
  - `--compare A B` runs both targets back to back, interleaved in blocks, and prints the difference in medians.
- **Gate:** `scripts/perf-latency.sh` runs `--compare alacritty spike` and fails if the spike's median is more than one frame (from the display refresh rate, default 16.7 ms) above Alacritty's. An `#[ignore]` integration test wraps the same check.
- **Errors:** typed errors in the library (`thiserror`), `anyhow` in `main`. Clear messages for: portal denied, no uinput access, the target window never appeared, and calibration failure.
- **Safety:**
  - The probe types only `.` and Backspace, and only after calibration has confirmed that the focused target window is the one reacting.
  - If calibration fails, it stops typing immediately.
  - The virtual device is destroyed on exit, including on Ctrl-C.

## Validation
- **Unit tests:** region diff and bounding box, statistics, the CSV writer, and argument parsing.
- **Integration (`#[ignore]`, needs a session):**
  - Alacritty median within a plausible range (above 0 and below 3 frames).
  - Samples spread across at least half a frame (proof that the random gap decorrelates from vsync).
