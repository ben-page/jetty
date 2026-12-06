#!/usr/bin/env bash
# Latency gate: keystroke-to-composited-frame latency, spike vs Alacritty.
# See docs/adr/0010-wayland-latency-probe.md.
#
# Builds the spike and the probe in release mode, then runs
#   latency-probe compare alacritty spike --gate --refresh-hz "$REFRESH_HZ"
# (4 blocks x 50 samples per terminal, interleaved). The gate fails if the
# spike's median latency is more than one frame above Alacritty's.
#
# Needs a graphical Wayland session and /dev/uinput access. The first run
# opens a screen-share dialog (approve it; the choice is saved). While it
# runs it launches terminal windows and types `.` and Backspace into them,
# so do not touch the keyboard or mouse until it finishes.
#
# Environment: REFRESH_HZ  display refresh rate in Hz (default 60).
# Extra arguments are passed to `latency-probe compare`.
# Exit codes (the probe's): 0 pass, 1 gate failed, 2 error, 130 cancelled.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

(cd spike && cargo build --release --workspace)
cargo build --release -p latency-probe

status=0
target/release/latency-probe compare alacritty spike --gate \
  --refresh-hz "${REFRESH_HZ:-60}" "$@" || status=$?
exit "$status"
