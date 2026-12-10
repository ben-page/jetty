# Shared setup for the slice benchmarks (sourced, not executed).
# Locates the pinned reference tools (installed by scripts/bench-setup.sh into BENCH_TOOLS) and the jetty release
# binaries, and provides helpers to run jetty with a private XDG environment. BENCH_HEADLESS=1 skips the private
# environment; BENCH_NO_OUT=1 also skips creating OUT (for a caller that writes nowhere but BENCH_TOOLS).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MAIN="$(cd "$ROOT" && dirname "$(cd "$(git rev-parse --git-common-dir)" && pwd)")"
SPIKE_BIN="${SPIKE_BIN:-$MAIN/spike/target/release}"
# The reference tools: one directory shared by every worktree, outside spike/ (git-ignored under target/). The layout
# is defined here and nowhere else: tools/bin/{alacritty,hyperfine} (cargo's --root), vtebench/ (a checkout of
# PIN_VTEBENCH, built in place) and the test file.
BENCH_TOOLS="${BENCH_TOOLS:-$MAIN/target/bench-tools}"
ALACRITTY="$BENCH_TOOLS/tools/bin/alacritty"
HYPERFINE="$BENCH_TOOLS/tools/bin/hyperfine"
DATA="$BENCH_TOOLS/spike-100mb.txt"
VTE_DIR="$BENCH_TOOLS/vtebench"
VTE_BIN="$VTE_DIR/target/release/vtebench"
VTE_BENCHMARKS="$VTE_DIR/benchmarks"
# The pins: the only versions a release gate accepts. Change them here, run scripts/bench-setup.sh, and say why in the
# commit. The test file is `cat`'s input; its bytes are fixed by `make_data` in bench-setup.sh.
PIN_ALACRITTY=0.17.0
PIN_HYPERFINE=2.0.0
PIN_VTEBENCH_URL=https://github.com/alacritty/vtebench
PIN_VTEBENCH=ead80032e57dee2e75f0b51f2ea67528647d9944
PIN_DATA_SIZE=104857662
PIN_DATA_SHA256=7cb09521659fa77b2a1aabf8783738d41e640dec049d95f1232268a199c4f533
SPIKE_CLIENT="$SPIKE_BIN/spike_client"
SPIKE_SERVER="$SPIKE_BIN/spike-server"
# build_release_apps: the one release build of the binaries the gates run, each app alone (a build of several packages
# at once unifies their dependencies' features and links different binaries), from the lockfile. The app list is
# install.sh's.
source "$ROOT/scripts/install.sh"
build_release_apps() {
  local dir pkg
  while read -r dir pkg; do cargo build --release --locked -p "$pkg" || return; done < <(apps)
}
JETTY="$ROOT/target/release/jetty"
JETTY_SERVER="$ROOT/target/release/jetty-server"
OUT="${OUT:-$ROOT/target/bench-slice}"
# One grid for all three terminals: the spike client's fixed 900x560 window is 103x28, so
# Alacritty gets these dimensions and jetty gets `--grid` (JETTY_GRID). Changing them changes
# only Alacritty and jetty, never the spike.
COLS="${COLS:-103}"
ROWS="${ROWS:-28}"
JETTY_GRID="--grid ${COLS}x${ROWS}"

# require FILE...: stop unless every file exists (a Jetty binary or another build product). Each script names the files
# it needs.
require() {
  local f
  for f in "$@"; do
    [ -e "$f" ] || { echo "missing: $f (build each app alone with scripts/release-gate.sh, or build_release_apps in scripts/bench-common.sh)" >&2; exit 1; }
  done
}
# require_tools FILE...: the same for the reference tools, which bench-setup.sh installs.
require_tools() {
  local f
  for f in "$@"; do
    [ -e "$f" ] || { echo "missing: $f (install the reference tools with scripts/bench-setup.sh)" >&2; exit 1; }
  done
}
[ -n "${BENCH_NO_OUT:-}" ] || mkdir -p "$OUT"

# Windows must be able to reach the compositor even though XDG_RUNTIME_DIR is replaced.
if [ -n "${WAYLAND_DISPLAY:-}" ] && [ "${WAYLAND_DISPLAY#/}" = "$WAYLAND_DISPLAY" ] && [ -n "${XDG_RUNTIME_DIR:-}" ]; then
  export WAYLAND_DISPLAY="$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"
fi

# Every process this benchmark starts inherits BENCH_TAG, so we can find (and only ever kill)
# our own processes, including ones started inside hyperfine --prepare or via setsid.
# Helper scripts invoked by the benchmark inherit JROOT/BENCH_TAG and reuse them.
export BENCH_TAG="${BENCH_TAG:-jetty-bench-$$-$RANDOM}"
OWNER_PID="${OWNER_PID:-$$}"
export OWNER_PID
# bench_traps: the owner script's cleanup, in one place. EXIT runs cleanup_common (kills what we started, removes
# JROOT); INT exits 130 and TERM exits 143 (128 + the signal), so a signal also runs the EXIT trap. Sourcing this file
# calls it as soon as it creates JROOT, so no exit after the temp directory exists leaks it; the scripts set no trap
# of their own. A script that needs more at exit composes: `trap 'my_cleanup; cleanup_common' EXIT`.
bench_traps() {
  trap cleanup_common EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
}
# The private XDG environment is for scripts that start jetty; a headless script sets
# BENCH_HEADLESS=1 before sourcing this file and gets none of it.
if [ -z "${BENCH_HEADLESS:-}" ]; then
  if [ -z "${JROOT:-}" ]; then
    JROOT="$(mktemp -d)"
    bench_traps # the owner only: a helper script inherits JROOT and must not kill the owner's processes at its exit
    mkdir -p "$JROOT/run" "$JROOT/state" "$JROOT/cfg/jetty"
    chmod 700 "$JROOT/run"
  fi
  export JROOT
  JENV=(env "XDG_RUNTIME_DIR=$JROOT/run" "XDG_STATE_HOME=$JROOT/state" "XDG_CONFIG_HOME=$JROOT/cfg")
  JENV_STR="XDG_RUNTIME_DIR=$JROOT/run XDG_STATE_HOME=$JROOT/state XDG_CONFIG_HOME=$JROOT/cfg"
  SOCK="$JROOT/run/jetty/server.sock"
fi

# own_pids [COMM]: PIDs of processes carrying our BENCH_TAG (optionally only those named COMM),
# never this shell or its subshells.
own_pids() {
  local d pid comm
  for d in /proc/[0-9]*; do
    pid=${d#/proc/}
    [ "$pid" = "$$" ] || [ "$pid" = "$BASHPID" ] || [ "$pid" = "$OWNER_PID" ] && continue
    [ -r "$d/environ" ] || continue
    comm=$(cat "$d/comm" 2>/dev/null) || continue
    case $comm in tr | grep | cat) continue ;; esac # this scan's own helpers
    if [ -n "${1:-}" ]; then
      [ "$comm" = "$1" ] || continue
    fi
    # One process reads the file: a pipe into `grep -q` would kill `tr` on a long environment, and pipefail would
    # turn a match into a miss.
    grep -qzxF "BENCH_TAG=$BENCH_TAG" "$d/environ" 2>/dev/null && echo "$pid"
  done
  return 0 # the last process scanned not matching is not a failure (set -e callers)
}

# first_own_pid COMM: the first PID own_pids lists for COMM, or nothing. Captures the list instead of piping it to
# `head`, which would close the pipe on a writer that still has output.
first_own_pid() {
  local pids
  pids=$(own_pids "$@")
  echo "${pids%%$'\n'*}"
}

# kill_own: TERM everything we started, then KILL what is left after 2 s.
kill_own() {
  local pids i
  pids=$(own_pids) || true
  [ -z "$pids" ] && return 0
  # shellcheck disable=SC2086
  kill $pids 2>/dev/null || true
  for i in 1 2 3 4 5 6 7 8; do
    sleep 0.25
    pids=$(own_pids) || true
    [ -z "$pids" ] && return 0
  done
  # shellcheck disable=SC2086
  kill -9 $pids 2>/dev/null || true
}

cleanup_common() {
  kill_own
  [ "$OWNER_PID" = "$$" ] && [ -n "${JROOT:-}" ] && rm -rf "$JROOT"
  return 0
}

# wait_own_gone COMM SECS: wait until none of our COMM processes remain (kill them at the deadline).
wait_own_gone() {
  local n=$(($2 * 10)) i
  for i in $(seq 1 "$n"); do
    [ -z "$(own_pids "$1")" ] && return 0
    sleep 0.1
  done
  echo "warning: our $1 still running after $2 s; killing it" >&2
  # shellcheck disable=SC2046
  kill $(own_pids "$1") 2>/dev/null || true
  sleep 0.5
}

# jetty_config CMD: make new jetty servers run `sh -c CMD` instead of the login shell.
jetty_config() {
  printf 'shell = ["sh", "-c", "%s"]\n' "${1//\"/\\\"}" >"$JROOT/cfg/jetty/config.toml"
}

# listening_unix PATTERN: true when /proc/net/unix lists a listening socket whose name ends with
# it: flags (column 4) carry __SO_ACCEPTCON (00010000, set by listen()) and the state (column 6)
# is unconnected. A socket that is only bound has flags 00000000.
listening_unix() {
  awk -v p="$1" '$NF ~ p"$" && $4 == "00010000" && $6 == "01" { f = 1 } END { exit !f }' /proc/net/unix
}

# Start a background jetty server in the private environment: wait for the previous one to be
# gone, remove the stale socket file, start, then wait until the socket is really listening.
# The tray helper is off unless BENCH_TRAY=1: it talks to the session bus, which the private
# XDG_RUNTIME_DIR does not hide (DBUS_SESSION_BUS_ADDRESS wins), so it could reach the owner's tray.
jetty_server_start() {
  wait_own_gone jetty-server 10
  rm -f "$SOCK"
  (setsid "${JENV[@]}" "JETTY_TRAY=${BENCH_TRAY:-0}" "$JETTY_SERVER" --foreground >/dev/null 2>&1 &)
  local i
  for i in $(seq 1 100); do
    listening_unix "$SOCK" && return 0
    sleep 0.05
  done
  echo "jetty-server did not start listening on $SOCK" >&2
  return 1
}

# spike_server_start NAME CMD...: start a spike server (abstract socket NAME) and wait until it listens.
spike_server_start() {
  local name=$1 i
  shift
  wait_own_gone spike-server 10
  "$SPIKE_SERVER" --socket "$name" -- "$@" >/dev/null 2>&1 &
  for i in $(seq 1 100); do
    listening_unix "@$name" && return 0
    sleep 0.05
  done
  echo "spike-server did not start listening on @$name" >&2
  return 1
}

# tool_version TOOL: the version number TOOL's own `--version` reports (`alacritty 0.17.0` gives 0.17.0); nothing when
# the tool is missing or the call fails.
tool_version() {
  local out v
  out="$("$1" --version 2>/dev/null)" || return 0
  read -r _ v _ <<<"$out"
  echo "$v"
}
# vte_head: the commit checked out in the vtebench directory; nothing unless it is a checkout of its own (a bare
# `git rev-parse` there would find the enclosing repository's HEAD).
vte_head() {
  [ -e "$VTE_DIR/.git" ] || return 0
  git -C "$VTE_DIR" rev-parse HEAD 2>/dev/null || true
}
# data_size, data_sha256: the test file's size and sha256 (nothing when it is missing).
data_size() { [ -f "$DATA" ] && stat -c %s "$DATA" || true; }
data_sha256() { [ -f "$DATA" ] && { sha256sum "$DATA" | cut -d' ' -f1; } || true; }

# pin_status TOOL: nothing when TOOL (alacritty, hyperfine, vtebench or data) is on its pin, else one line naming what
# was found and the pin.
pin_status() {
  local found
  case "$1" in
    alacritty | hyperfine)
      local var="PIN_${1^^}" binvar="${1^^}"
      local bin="${!binvar}"
      [ -x "$bin" ] || { echo "$1: missing (pinned ${!var})"; return 0; }
      found="$(tool_version "$bin")"
      [ "$found" = "${!var}" ] || echo "$1: found ${found:-no version (--version failed)}, pinned ${!var}" ;;
    vtebench)
      found="$(vte_head)"
      if [ -z "$found" ]; then echo "vtebench: no checkout at $VTE_DIR (pinned $PIN_VTEBENCH)"
      elif [ "$found" != "$PIN_VTEBENCH" ]; then echo "vtebench: found commit $found, pinned $PIN_VTEBENCH"
      elif [ ! -x "$VTE_BIN" ] || [ ! -d "$VTE_BENCHMARKS" ]; then echo "vtebench: $PIN_VTEBENCH is checked out but not built"
      fi ;;
    data)
      found="$(data_size)"
      if [ -z "$found" ]; then echo "data: missing $DATA"
      elif [ "$found" != "$PIN_DATA_SIZE" ]; then echo "data: found $found bytes, pinned $PIN_DATA_SIZE"
      else
        found="$(data_sha256)"
        [ "$found" = "$PIN_DATA_SHA256" ] || echo "data: found sha256 $found, pinned $PIN_DATA_SHA256"
      fi ;;
  esac
  return 0
}
PIN_TOOLS=(alacritty hyperfine vtebench data)
# check_pins: print each reference tool that is missing or off its pin (stderr) and return 1; return 0 when all four
# are on their pins.
check_pins() {
  local t line bad=0
  for t in "${PIN_TOOLS[@]}"; do
    line="$(pin_status "$t")"
    [ -z "$line" ] || { echo "$line" >&2; bad=1; }
  done
  return "$bad"
}

env_report() {
  echo "governor: $(cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor 2>/dev/null || echo n/a)"
  echo "load average: $(cut -d' ' -f1-3 /proc/loadavg)"
  echo "kernel: $(uname -r)"
  echo "cpu: $(awk -F': ' '/model name/ { print $2; exit }' /proc/cpuinfo)"
  echo "session: ${XDG_SESSION_TYPE:-?} / ${XDG_CURRENT_DESKTOP:-?}"
  local v
  v="$(tool_version "$ALACRITTY")"; echo "alacritty: ${v:-not installed}"
  v="$(tool_version "$HYPERFINE")"; echo "hyperfine: ${v:-not installed}"
  echo "vtebench commit: $(vte_head | grep . || echo not installed)"
  echo "test file: $(data_size | grep . || echo not installed) bytes, sha256 $(data_sha256 | grep . || echo n/a)"
}

# screen_lock_hint: loginctl's LockedHint for this session (`no` when unlocked). Empty when it
# cannot be read. A function so a check can stub it.
screen_lock_hint() {
  loginctl show-session "${XDG_SESSION_ID:-}" -p LockedHint --value 2>/dev/null || true
}

# preflight: the windowed scripts' checks before measuring (call it first; exit 2 on failure).
# The CPU governor must be `performance` and the 1-minute load average under MAX_LOAD (default
# 1.0); ALLOW_NOISY=1 turns those two into warnings. The screen must not be locked (a locked
# screen composites nothing useful); that is never waived. GOVERNOR_FILE and LOADAVG_FILE name
# the files read (defaults: sysfs and /proc), for checking the arithmetic.
preflight() {
  local gov load max="${MAX_LOAD:-1.0}" bad=0 lock
  gov=$(cat "${GOVERNOR_FILE:-/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor}" 2>/dev/null || echo n/a)
  load=$(cut -d' ' -f1 "${LOADAVG_FILE:-/proc/loadavg}")
  if [ "$gov" != performance ]; then
    echo "preflight: CPU governor is '$gov', not 'performance'" >&2
    bad=1
  fi
  if awk -v l="$load" -v m="$max" 'BEGIN { exit !(l >= m) }'; then
    echo "preflight: 1-minute load average $load is not under $max (MAX_LOAD)" >&2
    bad=1
  fi
  if [ "$bad" = 1 ]; then
    if [ "${ALLOW_NOISY:-}" = 1 ]; then
      echo "preflight: continuing because ALLOW_NOISY=1; the numbers are not gate-grade" >&2
    else
      echo "preflight: set ALLOW_NOISY=1 to measure anyway (numbers are then not gate-grade)" >&2
      exit 2
    fi
  fi
  lock=$(screen_lock_hint)
  if [ "$lock" != no ]; then
    echo "preflight: the screen is locked or its state is unknown (LockedHint='$lock'); unlock it and keep it unlocked" >&2
    exit 2
  fi
}

# postflight: fail the run (exit 2) if the screen locked while it ran: the numbers are invalid.
postflight() {
  local lock
  lock=$(screen_lock_hint)
  if [ "$lock" != no ]; then
    echo "postflight: the screen locked during the run (LockedHint='$lock'); discard these numbers" >&2
    exit 2
  fi
}
