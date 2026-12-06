# Shared setup for the slice benchmarks (sourced, not executed).
# Locates the spike tools (git-ignored, in the main checkout) and the jetty release binaries,
# and provides helpers to run jetty with a private XDG environment.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MAIN="$(cd "$ROOT" && dirname "$(cd "$(git rev-parse --git-common-dir)" && pwd)")"
SPIKE_BENCH="${SPIKE_BENCH:-$MAIN/spike/target/bench}"
SPIKE_BIN="${SPIKE_BIN:-$MAIN/spike/target/release}"
ALACRITTY="$SPIKE_BENCH/tools/bin/alacritty"
HYPERFINE="$SPIKE_BENCH/tools/bin/hyperfine"
DATA="$SPIKE_BENCH/spike-100mb.txt"
VTE_BIN="$SPIKE_BENCH/vtebench/target/release/vtebench"
VTE_BENCHMARKS="$SPIKE_BENCH/vtebench/benchmarks"
SPIKE_CLIENT="$SPIKE_BIN/spike_client"
SPIKE_SERVER="$SPIKE_BIN/spike-server"
JETTY="$ROOT/target/release/jetty"
JETTY_SERVER="$ROOT/target/release/jetty-server"
OUT="${OUT:-$ROOT/target/bench-slice}"
# Grid for Alacritty (the spike client's 900x560 window is 103x28; jetty's 960x600 is 109x28).
COLS="${COLS:-103}"
ROWS="${ROWS:-28}"

for f in "$ALACRITTY" "$HYPERFINE" "$DATA" "$VTE_BIN" "$SPIKE_CLIENT" "$SPIKE_SERVER" "$JETTY" "$JETTY_SERVER"; do
  [ -e "$f" ] || { echo "missing: $f (build jetty with 'cargo build --release --workspace')" >&2; exit 1; }
done
mkdir -p "$OUT"

# Windows must be able to reach the compositor even though XDG_RUNTIME_DIR is replaced.
if [ -n "${WAYLAND_DISPLAY:-}" ] && [ "${WAYLAND_DISPLAY#/}" = "$WAYLAND_DISPLAY" ] && [ -n "${XDG_RUNTIME_DIR:-}" ]; then
  export WAYLAND_DISPLAY="$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"
fi

# Private jetty environment: fresh runtime/state/config dirs. The server exits when its last
# terminal ends, so the same dirs serve every run.
JROOT="$(mktemp -d)"
mkdir -p "$JROOT/run" "$JROOT/state" "$JROOT/cfg/jetty"
chmod 700 "$JROOT/run"
JENV=(env "XDG_RUNTIME_DIR=$JROOT/run" "XDG_STATE_HOME=$JROOT/state" "XDG_CONFIG_HOME=$JROOT/cfg")
JENV_STR="XDG_RUNTIME_DIR=$JROOT/run XDG_STATE_HOME=$JROOT/state XDG_CONFIG_HOME=$JROOT/cfg"
cleanup_common() {
  pkill -x jetty-server 2>/dev/null || true
  pkill -x spike-server 2>/dev/null || true
  rm -rf "$JROOT"
}

# jetty_config CMD: make new jetty servers run `sh -c CMD` instead of the login shell.
jetty_config() {
  printf 'shell = ["sh", "-c", "%s"]\n' "${1//\"/\\\"}" >"$JROOT/cfg/jetty/config.toml"
}

# Start a background jetty server in the private environment and wait for its socket.
jetty_server_start() {
  (setsid "${JENV[@]}" "$JETTY_SERVER" --foreground >/dev/null 2>&1 &)
  local i
  for i in $(seq 1 50); do
    [ -S "$JROOT/run/jetty/server.sock" ] && return 0
    sleep 0.05
  done
  echo "jetty-server did not come up" >&2
  return 1
}

env_report() {
  echo "governor: $(cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor 2>/dev/null || echo n/a)"
  echo "load average: $(cut -d' ' -f1-3 /proc/loadavg)"
  echo "kernel: $(uname -r)"
  echo "cpu: $(awk -F': ' '/model name/ { print $2; exit }' /proc/cpuinfo)"
  echo "session: ${XDG_SESSION_TYPE:-?} / ${XDG_CURRENT_DESKTOP:-?}"
}
