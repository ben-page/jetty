# 0010. Wayland latency probe as the latency gate

- Status: Proposed (becomes Accepted after the owner's first live gate run)
- Date: 2026-12-05
- Deciders: owner, Claude session

## Context
Spec §6 requires keystroke-to-screen latency on par with Alacritty, within about one frame. ADR-0002 and ADR-0009 left toolkit confirmation for latency pending a Typometer session. Typometer doesn't work on KDE Plasma Wayland: its injected keys never reached the target, even after the permission prompt was approved. We need a repeatable measurement that can also act as a gate. Design: `docs/superpowers/specs/2026-12-05-latency-probe-design.md`.

## Decision
Build our own probe, `tools/latency-probe`, and use it as the latency gate.
- **Input:** a virtual keyboard through `/dev/uinput` types `.` and Backspace.
- **Observation:** the xdg-desktop-portal ScreenCast plus PipeWire, with frames timestamped on arrival.
- **Calibration:** before sampling, typing `.` must change a region that is stable across repeats, small (under 5% of the screen) and quiet otherwise. If not, the probe stops typing and reports an error.
- **Sampling:** random gaps of 50–150 ms, so samples decorrelate from vsync. Terminals are compared in interleaved A/B blocks, each launched fresh and recalibrated. Timeouts are counted and reported, never dropped.
- **Gate:** `scripts/perf-latency.sh` runs `compare alacritty spike --gate`. It fails if p50(spike) − p50(Alacritty) exceeds one frame at the display refresh rate. An `#[ignore]` test (`live_gate_spike_vs_alacritty`) wraps the same check.

## Alternatives considered
- **Phone slow-motion video:** true end-to-end, but manual. Rejected by the owner.
- **Typometer under X11/XWayland:** measures the X11 path, not the Wayland path the owner uses, and failed on Plasma Wayland.
- **Hardware light sensor:** overkill for now.
- **Keyspeed (GNOME):** measures event delivery to its own window, not a terminal's rendering.

## Consequences
- The portal asks for approval once per machine; a restore token is then stored in `$XDG_STATE_HOME/latency-probe/`.
- The probe measures key injection to a composited frame received. It excludes display scan-out and pixel response. These are the same for every terminal, so comparisons are fair, but absolute numbers are not end-to-end.
- The gate is opt-in and not in CI, since it needs a graphical session and types into real windows.
- Linux and Wayland only for now; only KWin has been tested.
- Known limit: a change that happens only in step with typing can't be told apart from the typed text.
- Plans touching `render`, `ui`, `server` or `protocol` must pass the gate before merge (standards §3).
- When the gate first runs, the results doc is updated and ADR-0002, ADR-0009 and this ADR are flipped to Accepted if it passes.
