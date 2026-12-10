#!/usr/bin/env bash
# Latency gate: keystroke-to-composited-frame latency, a terminal under test
# (B) vs Alacritty (A). See docs/adr/0013-wayland-latency-probe.md.
#
# Builds the probe (and the spike, if B is the spike; the Jetty server and client, if B is
# jetty) in release mode, then
# runs
#   latency-probe compare alacritty "$LATENCY_TARGET" --gate --alacritty "$ALACRITTY" --refresh-hz "$REFRESH_HZ"
# where ALACRITTY is the pinned reference build (scripts/bench-common.sh; scripts/bench-setup.sh installs it)
# (4 blocks x 50 samples per terminal, interleaved). The gate fails if B's
# median is more than one frame above Alacritty's (timeouts rank as the
# slowest samples), if more than 5% of either terminal's samples time out,
# or if either result is implausible (p50 outside (0, 3 frames], or spread
# under half a frame). The probe prints every reason.
#
# Needs a graphical Wayland session and /dev/uinput access. The first run
# opens a screen-share dialog (approve it; the choice is saved). While it
# runs it launches terminal windows and types `.` and Backspace into them,
# so do not touch the keyboard or mouse until it finishes.
#
# To abort: press Ctrl-C in the terminal running this script (exit 130), or
# in the target window: that ends the target, and the probe stops typing
# before its next key (exit 2).
#
# Environment:
#   REFRESH_HZ      your monitor's refresh rate in Hz (default 60). Set it:
#                   one frame is the gate's threshold, and 60 is lenient on a
#                   faster monitor. The probe prints the capture's negotiated
#                   rate and warns if this differs by more than 5%. Set the
#                   rate here, not with --refresh-hz: the script already
#                   passes that flag, and clap rejects it given twice.
#   LATENCY_TARGET  terminal B: a preset (spike, jetty) or a shell command (see
#                   `latency-probe run --help`); default spike. scripts/release-gate.sh
#                   gates the `jetty` preset (standards.md §3): it runs the
#                   release server and client in a private XDG environment, so
#                   it never touches a running Jetty.
# Extra arguments are passed to `latency-probe compare`.
# Exit codes: the probe's (0 pass, 1 gate failed, 2 error, 130 cancelled);
# if a build fails, cargo's exit code (usually 101).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

TARGET_B="${LATENCY_TARGET:-spike}"

# Terminal A is the pinned Alacritty bench-setup.sh installs, not whatever the probe's preset would find.
ALACRITTY="$(BENCH_HEADLESS=1 BENCH_NO_OUT=1; source "$ROOT/scripts/bench-common.sh"; require_tools "$ALACRITTY"; echo "$ALACRITTY")"

if [[ "$TARGET_B" == spike ]]; then
  (cd spike && cargo build --release --workspace)
fi
if [[ "$TARGET_B" == jetty ]]; then
  (BENCH_HEADLESS=1 BENCH_NO_OUT=1; source "$ROOT/scripts/bench-common.sh"; build_release_apps)
fi
cargo build --release --locked -p jetty-latency-probe

status=0
target/release/latency-probe compare alacritty "$TARGET_B" --gate \
  --alacritty "$ALACRITTY" --refresh-hz "${REFRESH_HZ:-60}" "$@" || status=$?

# The jetty preset's launches leave their server and client logs, with the latency trace, here as jetty-<n>.log, and
# the probe's samples of each launch as probe-<n>.log: print where the key's time went, so the split lands in this
# run's output. Each probe log goes with its launch's jetty log (the per-key waterfall); a launch without one (it
# never sampled) is left out, and with no probe log at all the jetty logs get the three-stage split. Not fatal: a
# failed split only warns.
if [[ "$TARGET_B" == jetty ]]; then
  trace_dir="$ROOT/target/gate/latency-trace"
  jetty_logs=() pairs=()
  for log in "$trace_dir"/jetty-*.log; do
    [ -e "$log" ] || continue
    jetty_logs+=("$log")
    probe_log="$trace_dir/probe-${log##*/jetty-}"
    if [ -e "$probe_log" ]; then pairs+=(--probe "$probe_log" "$log"); fi
  done
  if [ ${#pairs[@]} -gt 0 ]; then
    echo "== latency split (scripts/latency-split.sh --probe, each jetty launch's probe samples and trace)"
    bash "$ROOT/scripts/latency-split.sh" "${pairs[@]}" || echo "warning: latency-split.sh failed (exit $?); the probe's result is unchanged" >&2
  elif [ ${#jetty_logs[@]} -gt 0 ]; then
    echo "== latency split (scripts/latency-split.sh, the jetty launches' traces)"
    bash "$ROOT/scripts/latency-split.sh" "${jetty_logs[@]}" || echo "warning: latency-split.sh failed (exit $?); the probe's result is unchanged" >&2
  fi
fi
exit "$status"
