#!/usr/bin/env bash
# Tests for scripts/release-gate.sh against throwaway repos in a temp directory, with stub gate scripts.
# Run: bash scripts/tests/release-gate.test.sh   (prints PASS/FAIL per test and `Passed: N, Failed: M`; exits non-zero on any failure)
#
# Safety: release-gate.sh finds its repository from its own path (a copy in each throwaway repo), and the tests
# also run it from inside another throwaway repo; every call runs inside the temp directory, the whole run starts inside the temp directory, and any path that is empty or outside it aborts the run
# before a git command can touch another repository. The real gate scripts are never run: the stubs replace them.
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
cd "$TMP" || exit 99
export GIT_CEILING_DIRECTORIES="$TMP"
PASS=0; FAIL=0; FAILED=()

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }
# Abort the whole run unless $1 is a non-empty path inside $TMP.
inside() { case "${1:-}" in "$TMP"/?*) ;; *) echo "ABORT: path '${1:-}' is empty or outside $TMP" >&2; exit 99 ;; esac; }

# Stubs live outside the repos. Each gate stub appends its name to $ORDER_LOG, writes its environment to
# $STUB_ENV_DIR/<name>.env, prints canned output in the formats of the real gates and exits with $<NAME>_RC.
STUBS="$TMP/stubs"; mkdir -p "$STUBS"
cat > "$STUBS/gate.sh" <<'STUB'
#!/usr/bin/env bash
name="$(basename "$0" .sh)"; upper="$(tr a-z A-Z <<<"$name")"
echo "$name" >> "$ORDER_LOG"
env > "$STUB_ENV_DIR/$name.env"
if [ -n "${INHIBIT_PID_FILE:-}" ]; then
  if [ -s "$INHIBIT_PID_FILE" ] && kill -0 "$(cat "$INHIBIT_PID_FILE")" 2>/dev/null; then echo "$name alive" >> "$INHIBIT_LOG"; else echo "$name dead" >> "$INHIBIT_LOG"; fi
fi
case "$name" in
  idle)
    [ "${IDLE_QUIET:-0}" = 1 ] || cat <<'OUT'
INFO idle sample window 30 s
PASS idle CPU over 30 s, server + client: 0.05 % (<= 0.20)
PASS client RSS: 60000000 B (< 100000000)
PASS server RSS, idle: 5000000 B (< 10000000)
PASS server RSS after scrollback: 8000000 B (< 10000000)
OUT
    [ "${IDLE_FAILLINE:-0}" != 1 ] || echo "FAIL server RSS, idle: 12000000 B (needs < 10000000)"
    ;;
  slice)
    if [ "${SLICE_FAILING:-0}" = 1 ]; then
      cat <<'OUT'
scrolling                      alacritty=    100.0ms jetty=    105.3ms  alacritty/jetty= 0.95 (medians) PASS
unicode                        alacritty=    100.0ms jetty=    142.9ms  alacritty/jetty= 0.70 (medians) FAIL
dense_cells                    FAIL (no samples: alacritty=0 jetty=3)

FAIL: 2 case(s) below 0.80: unicode, dense_cells
OUT
      exit "${SLICE_RC:-1}"
    fi
    cat <<'OUT'
scrolling                      alacritty=    100.0ms jetty=    105.3ms  alacritty/jetty= 0.95 (medians) PASS
unicode                        alacritty=    100.0ms jetty=    123.5ms  alacritty/jetty= 0.81 (medians) PASS
cat                            alacritty=    100.0ms jetty=     90.9ms  alacritty/jetty= 1.10 (medians) PASS

PASS: every case at or above 0.80
OUT
    [ -z "${SLICE_READY:-}" ] || { touch "$SLICE_READY"; sleep 30; }
    ;;
  latency)
    cat <<'OUT'
gate medians (timeouts rank slowest): A 7.9 ms, B 11.1 ms; Δp50 = +3.2 ms; one frame at 120 Hz = 8.3 ms
gate: PASS
OUT
    ;;
esac
rc_var="${upper}_RC"; exit "${!rc_var:-0}"
STUB
for g in idle slice latency; do cp "$STUBS/gate.sh" "$STUBS/$g.sh"; done
# The real-daemon D-Bus suite: logs to $DBUS_LOG, prints the closing line of scripts/check-ignored.sh, exits $DBUS_RC.
cat > "$STUBS/dbus.sh" <<'STUB'
#!/usr/bin/env bash
echo dbus >> "$DBUS_LOG"
if [ "${DBUS_RC:-0}" = 0 ]; then echo "dbus: Passed: 7, Failed: 0"; else echo "dbus: Passed: 5, Failed: 2"; fi
exit "${DBUS_RC:-0}"
STUB
# A build that leaves a marker, and a preflight that counts its calls and exits 2 on call $PREFLIGHT_FAIL_ON.
cat > "$STUBS/build.sh" <<'STUB'
#!/usr/bin/env bash
touch "$BUILD_MARKER"
STUB
cat > "$STUBS/preflight.sh" <<'STUB'
#!/usr/bin/env bash
echo x >> "$PREFLIGHT_LOG"
[ "$(wc -l < "$PREFLIGHT_LOG")" != "${PREFLIGHT_FAIL_ON:-0}" ] || { echo "preflight: stub refusal" >&2; exit 2; }
STUB
# A stub inhibitor: records its pid and its child's pid, then blocks until killed.
cat > "$STUBS/inhibit.sh" <<'STUB'
#!/usr/bin/env bash
echo $$ > "$INHIBIT_PID_FILE"
sleep 1000 & echo $! > "$INHIBIT_PID_FILE.child"
wait
STUB
mkdir -p "$STUBS/inh"
printf '#!/usr/bin/env bash\necho "$*" > "$INHIBIT_ARGS_FILE"\nexec sleep 1000\n' > "$STUBS/inh/kde-inhibit"; chmod +x "$STUBS/inh/kde-inhibit"
# A fake loginctl for the default preflight's lock check: the screen is unlocked.
mkdir -p "$STUBS/bin"; printf '#!/usr/bin/env bash\necho no\n' > "$STUBS/bin/loginctl"; chmod +x "$STUBS/bin/loginctl"
# The refusals before the build read the screen lock through loginctl: every test sees the unlocked one.
export PATH="$STUBS/bin:$PATH"

# The reference tools, pinned in bench-common.sh (read from there, so the tests follow a pin change). Stub tools under
# $BENCH_TOOLS print the pinned versions; the vtebench checkout is a directory whose `.git/head` the stub git below
# reports (a throwaway repository cannot hold the pinned commit); the test file is the real one, made once by
# bench-setup.sh's own generator and hard-linked into each setup.
pin() { grep -E "^$1=" "$HERE/scripts/bench-common.sh" | head -1 | cut -d= -f2; }
P_ALA="$(pin PIN_ALACRITTY)"; P_HYP="$(pin PIN_HYPERFINE)"; P_VTE="$(pin PIN_VTEBENCH)"
P_SIZE="$(pin PIN_DATA_SIZE)"; P_SHA="$(pin PIN_DATA_SHA256)"
eval "$(sed -n '/^make_data() {/,/^}/p' "$HERE/scripts/bench-setup.sh")"
make_data "$TMP/data.txt"
REAL_GIT="$(command -v git)"
printf '#!/usr/bin/env bash\nif [ "${1:-}" = -C ] && [ "${3:-}" = rev-parse ] && [ "${4:-}" = HEAD ] && [ "$(basename "$2")" = vtebench ]; then cat "$2/.git/head"; exit 0; fi\nexec %s "$@"\n' "$REAL_GIT" > "$STUBS/bin/git"
chmod +x "$STUBS/bin/git"
# stub_tool NAME VERSION: an executable that prints `NAME VERSION` for --version.
stub_tool() { printf '#!/bin/sh\necho "%s %s"\n' "$1" "$2" > "$BENCH_TOOLS/tools/bin/$1"; chmod +x "$BENCH_TOOLS/tools/bin/$1"; }
# pinned_tools: BENCH_TOOLS holding every reference tool on its pin.
pinned_tools() {
  BENCH_TOOLS="$T/bench-tools"; inside "$BENCH_TOOLS"; mkdir -p "$BENCH_TOOLS/tools/bin" "$BENCH_TOOLS/vtebench/.git" "$BENCH_TOOLS/vtebench/benchmarks" "$BENCH_TOOLS/vtebench/target/release"
  stub_tool alacritty "$P_ALA"; stub_tool hyperfine "$P_HYP"
  echo "$P_VTE" > "$BENCH_TOOLS/vtebench/.git/head"; : > "$BENCH_TOOLS/vtebench/target/release/vtebench"; chmod +x "$BENCH_TOOLS/vtebench/target/release/vtebench"
  ln "$TMP/data.txt" "$BENCH_TOOLS/spike-100mb.txt"
  export BENCH_TOOLS
}

# A fresh repo R with a clean tree. Sets the environment every test shares; individual tests override it.
setup() {
  T="$TMP/$1"; R="$T/jetty"; inside "$R"; mkdir -p "$R" "$T/env"
  git -C "$R" init -q -b main
  git -C "$R" config user.email t@example.invalid; git -C "$R" config user.name Test
  cp -r "$HERE/scripts" "$R/"; rm -rf "$R/scripts/tests"
  echo 'target/' > "$R/.gitignore"
  git -C "$R" add .gitignore scripts; git -C "$R" commit -q --no-verify -m one
  SHA="$(git -C "$R" rev-parse HEAD)"
  ORDER_LOG="$T/order.log"; STUB_ENV_DIR="$T/env"; BUILD_MARKER="$T/built"; PREFLIGHT_LOG="$T/preflight.log"
  : > "$ORDER_LOG"; : > "$PREFLIGHT_LOG"; pinned_tools
  echo "0.10 0.10 0.10" > "$T/load.ok"; echo "9.00 9.00 9.00" > "$T/load.high"; echo performance > "$T/governor"
  DBUS_LOG="$T/dbus.log"; : > "$DBUS_LOG"; export ORDER_LOG STUB_ENV_DIR BUILD_MARKER PREFLIGHT_LOG DBUS_LOG
  export RELEASE_GATE_DBUS="bash $STUBS/dbus.sh" RELEASE_GATE_DBUS_DAEMON=sh
  export RELEASE_GATE_IDLE="$STUBS/idle.sh" RELEASE_GATE_SLICE="$STUBS/slice.sh" RELEASE_GATE_LATENCY="$STUBS/latency.sh"
  export RELEASE_GATE_BUILD="bash $STUBS/build.sh" RELEASE_GATE_PREFLIGHT=true RELEASE_GATE_LOAD_WAIT=0
  export RELEASE_GATE_INHIBIT=none INHIBIT_PID_FILE="$T/inhibit.pid" INHIBIT_LOG="$T/inhibit.log" INHIBIT_ARGS_FILE="$T/inhibit.args"
  export REFRESH_HZ=120 LOADAVG_FILE="$T/load.ok" GOVERNOR_FILE="$T/governor" RELEASE_GATE_TEST=1
  unset CASES ROUNDS RUNS MAX_SECS COLS ROWS SPIKE_BIN SPIKE SUMMARY_ONLY TRAY_RUNS IDLE_AGENT BENCH_TRAY MAX_LOAD
  unset DBUS_RC ALLOW_NOISY IDLE_RC SLICE_RC LATENCY_RC IDLE_QUIET SLICE_READY PREFLIGHT_FAIL_ON MAX_LOAD IDLE_FAILLINE SLICE_FAILING
}
# Run release-gate in R. Sets OUT_TXT (stdout), ERR_TXT (stderr), rc and RUN (the newest run folder, if any).
gate() {
  inside "$R"
  OUT_TXT="$(cd "$R" && bash scripts/release-gate.sh 2>"$T/stderr")"; rc=$?
  ERR_TXT="$(cat "$T/stderr")"
  RUN="$(ls -d "$R"/target/gate/*/ 2>/dev/null | tail -1)"; RUN="${RUN%/}"
}
order() { tr '\n' ' ' < "$ORDER_LOG" | sed 's/ $//'; }
row() { grep -E "^$1 " <<<"$OUT_TXT"; }

t_all_pass_runs_in_order_and_exits_0() {
  setup a; gate
  [ $rc -eq 0 ] && [ "$(order)" = "idle slice latency" ] && [ "$(grep -c -E '^(idle|slice|latency) PASS ' <<<"$OUT_TXT")" = 3 ] \
    && [ "$(head -1 <<<"$OUT_TXT")" = "release-gate: $RUN" ] \
    && grep -q "$SHA" "$RUN/env.txt" && [ -s "$RUN/idle.txt" ] && [ -s "$RUN/slice.txt" ] && [ -s "$RUN/latency.txt" ] \
    && [ "$(tail -n +2 <<<"$OUT_TXT")" = "$(cat "$RUN/summary.txt")" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc order=$(order) out=$OUT_TXT"
}
t_failed_gate_continues_and_exits_1() {
  setup b; SLICE_RC=1 gate
  [ $rc -eq 1 ] && [ "$(order)" = "idle slice latency" ] && row slice | grep -q '^slice FAIL ' \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc order=$(order) out=$OUT_TXT"
}
# The real-daemon D-Bus suite is its own summary row, run after the windowed gates (it is not a measurement).
t_dbus_suite_passes_after_the_gates() {
  setup da; gate
  [ $rc -eq 0 ] && [ "$(cat "$DBUS_LOG")" = dbus ] && row dbus | grep -q '^dbus PASS .*Passed: 7, Failed: 0' && [ -s "$RUN/dbus.txt" ] \
    && [ "$(grep -n -E '^(latency|dbus) ' <<<"$OUT_TXT" | cut -d: -f2 | cut -d' ' -f1 | tr '\n' ' ')" = "latency dbus " ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc log=$(cat "$DBUS_LOG") out=$OUT_TXT"
}
t_dbus_suite_failure_fails_the_gate() {
  setup db; DBUS_RC=1 gate
  [ $rc -eq 1 ] && [ "$(order)" = "idle slice latency" ] && row dbus | grep -q '^dbus FAIL .*Passed: 5, Failed: 2' \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT_TXT"
}
t_dbus_suite_is_skipped_without_dbus_daemon() {
  setup dc; RELEASE_GATE_DBUS_DAEMON=no-such-dbus-daemon-here gate
  [ $rc -eq 0 ] && [ ! -s "$DBUS_LOG" ] && row dbus | grep -q '^dbus SKIPPED .*dbus-daemon is not on PATH' \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc log=$(cat "$DBUS_LOG") out=$OUT_TXT"
}
t_dbus_suite_does_not_run_after_a_stop() {
  setup dd; SLICE_RC=2 gate
  [ $rc -eq 2 ] && [ ! -s "$DBUS_LOG" ] && row dbus | grep -q '^dbus NOT RUN' \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT_TXT"
}
t_missing_result_fails() {
  setup c; IDLE_QUIET=1 gate
  [ $rc -eq 1 ] && row idle | grep -q '^idle FAIL no result (exit 0) ' && [ "$(order)" = "idle slice latency" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT_TXT"
}
t_other_exit_code_fails_and_continues() {
  setup d; LATENCY_RC=101 gate
  [ $rc -eq 1 ] && row latency | grep -q '^latency FAIL ' && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT_TXT"
}
t_environment_failure_stops_with_2() {
  setup e; SLICE_RC=2 gate
  [ $rc -eq 2 ] && [ "$(order)" = "idle slice" ] && row latency | grep -q '^latency NOT RUN' && [ -s "$RUN/summary.txt" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc order=$(order) out=$OUT_TXT"
}
t_cancel_stops_with_130() {
  setup f; IDLE_RC=130 gate
  [ $rc -eq 130 ] && [ "$(order)" = "idle" ] && row slice | grep -q '^slice NOT RUN' && row latency | grep -q '^latency NOT RUN' \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc order=$(order) out=$OUT_TXT"
}
t_terminated_gate_stops_the_run() {
  setup f2; IDLE_RC=143 gate
  [ $rc -eq 143 ] && [ "$(order)" = "idle" ] && row slice | grep -q '^slice NOT RUN' && row latency | grep -q '^latency NOT RUN' \
    && row idle | grep -q 'stopped: exit 143' && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc order=$(order) out=$OUT_TXT"
}
t_sigint_stops_and_keeps_partial_results() {
  setup g; inside "$R"; ready="$T/slice.ready"
  # A background job of a non-interactive shell starts with SIGINT ignored, and bash cannot trap what was ignored at
  # entry; python resets it, makes a new session, and execs the script, so the signal is real.
  (cd "$R" && SLICE_READY="$ready" exec python3 -I -c '
import os, signal, sys
signal.signal(signal.SIGINT, signal.SIG_DFL); os.setsid()
os.execvp("bash", ["bash", "scripts/release-gate.sh"])' >"$T/stdout" 2>"$T/stderr") &
  pid=$!
  for _ in $(seq 100); do [ -e "$ready" ] && break; sleep 0.1; done
  if [ ! -e "$ready" ]; then kill -KILL -- "-$pid" 2>/dev/null; wait "$pid" 2>/dev/null; bad "${FUNCNAME[0]}" "slice never became ready"; return; fi
  kill -INT -- "-$pid"
  wait "$pid"; rc=$?
  OUT_TXT="$(cat "$T/stdout")"; RUN="$(ls -d "$R"/target/gate/*/ | tail -1)"; RUN="${RUN%/}"
  [ $rc -eq 130 ] && [ "$(order)" = "idle slice" ] && row slice | grep -q '^slice NOT RUN stopped: exit 130 (' && row latency | grep -q '^latency NOT RUN (' && [ -s "$RUN/summary.txt" ] \
    && [ -s "$RUN/idle.txt" ] && row idle | grep -q '^idle PASS ' \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc order=$(order) out=$OUT_TXT"
}
# A refusal exits 2 before anything: no gate ran, no build, no run folder.
refused() {
  [ $rc -eq 2 ] && [ ! -s "$ORDER_LOG" ] && [ ! -e "$BUILD_MARKER" ] && [ ! -e "$R/target/gate" ] && [ -n "$ERR_TXT" ]
}
t_refuses_dirty_tree() {
  setup h; echo junk > "$R/untracked.txt"; gate
  refused && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc err=$ERR_TXT"
}
t_refuses_unset_refresh_hz() {
  setup i; REFRESH_HZ= gate
  refused && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc err=$ERR_TXT"
}
t_refuses_allow_noisy() {
  setup j; ALLOW_NOISY=1 gate
  refused && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc err=$ERR_TXT"
}
t_preflight_refusal_before_a_gate_stops() {
  setup k; RELEASE_GATE_PREFLIGHT="bash $STUBS/preflight.sh" PREFLIGHT_FAIL_ON=2 gate
  [ $rc -eq 2 ] && [ "$(order)" = "idle" ] && row slice | grep -q '^slice NOT RUN stopped: exit 2, preflight refused (' && row latency | grep -q '^latency NOT RUN (' \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc order=$(order) out=$OUT_TXT"
}
t_preflight_cancel_stops_with_130() {
  setup k2; cat > "$STUBS/preflight130.sh" <<'STUB'
#!/usr/bin/env bash
echo x >> "$PREFLIGHT_LOG"
[ "$(wc -l < "$PREFLIGHT_LOG")" != 2 ] || exit 130
STUB
  RELEASE_GATE_PREFLIGHT="bash $STUBS/preflight130.sh" gate
  [ $rc -eq 130 ] && [ "$(order)" = "idle" ] && row slice | grep -q '^slice NOT RUN stopped: exit 130, preflight refused (' && row latency | grep -q '^latency NOT RUN (' \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc order=$(order) out=$OUT_TXT"
}
t_build_cancel_exits_130() {
  setup k3; printf '#!/usr/bin/env bash\nexit 130\n' > "$STUBS/build130.sh"
  RELEASE_GATE_BUILD="bash $STUBS/build130.sh" gate
  [ $rc -eq 130 ] && [ ! -s "$ORDER_LOG" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc order=$(order) err=$ERR_TXT"
}
t_load_wait_times_out_into_preflight() {
  setup l; unset RELEASE_GATE_PREFLIGHT; LOADAVG_FILE="$T/load.high" MAX_LOAD=1.0 PATH="$STUBS/bin:$PATH" gate
  [ $rc -eq 2 ] && grep -q 'load average 9.00 is not under 1.0' <<<"$ERR_TXT" && [ ! -s "$ORDER_LOG" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc err=$ERR_TXT"
}
# The governor and the screen lock are checked after the other refusals and before the build, so a refused run
# builds nothing (#80): exit 2, the build stub never ran, no gate ran.
t_governor_checked_before_build() {
  setup g1; echo powersave > "$T/governor"; gate
  refused && grep -q 'powersave' <<<"$ERR_TXT" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc err=$ERR_TXT built=$(ls "$BUILD_MARKER" 2>&1)"
}
t_screen_lock_checked_before_build() {
  setup g2; mkdir -p "$T/lockbin"; printf '#!/usr/bin/env bash\necho yes\n' > "$T/lockbin/loginctl"; chmod +x "$T/lockbin/loginctl"
  PATH="$T/lockbin:$PATH" gate
  refused && grep -q 'locked' <<<"$ERR_TXT" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc err=$ERR_TXT built=$(ls "$BUILD_MARKER" 2>&1)"
}
t_latency_gets_jetty_and_refresh_hz() {
  setup m; gate
  grep -qx 'LATENCY_TARGET=jetty' "$STUB_ENV_DIR/latency.env" && grep -qx 'REFRESH_HZ=120' "$STUB_ENV_DIR/latency.env" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$(grep -E 'LATENCY|REFRESH' "$STUB_ENV_DIR/latency.env")"
}
t_slice_out_is_in_run_folder() {
  setup n; gate
  grep -qx "OUT=$RUN/slice" "$STUB_ENV_DIR/slice.env" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$(grep '^OUT=' "$STUB_ENV_DIR/slice.env") run=$RUN"
}
# The default preflight path (sources bench-common.sh in a subshell, with a fake loginctl on PATH for the lock check)
# must leave none of its helper state in any gate's environment.
t_gates_inherit_no_bench_state() {
  setup o; unset RELEASE_GATE_PREFLIGHT; PATH="$STUBS/bin:$PATH" gate
  leaked="$(cat "$STUB_ENV_DIR"/*.env | grep -E '^(BENCH_TAG|OWNER_PID|JROOT|BENCH_HEADLESS)=')"
  [ $rc -eq 0 ] && [ "$(order)" = "idle slice latency" ] && [ -z "$leaked" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc order=$(order) leaked=$leaked err=$ERR_TXT"
}
t_reruns_get_their_own_folders() {
  setup p; gate; gate
  [ "$(ls "$R/target/gate" | wc -l)" = 2 ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$(ls "$R/target/gate")"
}
t_summary_headlines() {
  setup q; gate
  row slice | grep -q 'lowest alacritty/jetty 0.81 (unicode)' && row slice | grep -q '(every case >= 0.80)$' \
    && row latency | grep -q 'A 7.9 ms, B 11.1 ms, Δp50 +3.2 ms (Δp50 <= one frame at 120 Hz)$' \
    && [ "$(grep -c '^  PASS ' <<<"$OUT_TXT")" = 4 ] && grep -q '^  PASS client RSS: ' <<<"$OUT_TXT" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$OUT_TXT"
}

t_exit_0_with_fail_line_is_fail() {
  setup r; IDLE_FAILLINE=1 gate
  [ $rc -eq 1 ] && row idle | grep -q '^idle FAIL ' && [ "$(order)" = "idle slice latency" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT_TXT"
}
t_slice_failures_listed_under_row() {
  setup s; SLICE_FAILING=1 gate
  [ $rc -eq 1 ] && row slice | grep -q '^slice FAIL ' \
    && grep -q '^  unicode .* 0.70 (medians) FAIL$' <<<"$OUT_TXT" \
    && grep -q '^  dense_cells  *FAIL (no samples: alacritty=0 jetty=3)$' <<<"$OUT_TXT" \
    && grep -q '^  FAIL: 2 case(s) below 0.80: unicode, dense_cells$' <<<"$OUT_TXT" \
    && ! grep -q '^  scrolling ' <<<"$OUT_TXT" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT_TXT"
}
t_refuses_running_from_another_checkout() {
  setup t; O="$T/other"; inside "$O"; mkdir -p "$O"; git -C "$O" init -q -b main
  OUT_TXT="$(cd "$O" && bash "$R/scripts/release-gate.sh" 2>"$T/stderr")"; rc=$?; ERR_TXT="$(cat "$T/stderr")"
  [ $rc -eq 2 ] && [ ! -s "$ORDER_LOG" ] && [ ! -e "$BUILD_MARKER" ] && [ ! -e "$R/target/gate" ] && [ ! -e "$O/target/gate" ] \
    && grep -q "$R" <<<"$ERR_TXT" && grep -q "$O" <<<"$ERR_TXT" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc err=$ERR_TXT"
}
# The inhibitor must be alive while each gate runs and gone (with its child) after the run.
gone() { ! kill -0 "$(cat "$1")" 2>/dev/null; }
t_inhibitor_runs_during_gates_and_is_stopped() {
  setup u; RELEASE_GATE_INHIBIT="bash $STUBS/inhibit.sh" gate
  [ $rc -eq 0 ] && [ "$(tr '\n' ' ' < "$INHIBIT_LOG")" = "idle alive slice alive latency alive " ] \
    && gone "$INHIBIT_PID_FILE" && gone "$INHIBIT_PID_FILE.child" || { bad "${FUNCNAME[0]}" "success: rc=$rc log=$(cat "$INHIBIT_LOG") err=$ERR_TXT"; return; }
  setup u2; IDLE_RC=130 RELEASE_GATE_INHIBIT="bash $STUBS/inhibit.sh" gate
  [ $rc -eq 130 ] && [ "$(tr '\n' ' ' < "$INHIBIT_LOG")" = "idle alive " ] && gone "$INHIBIT_PID_FILE" && gone "$INHIBIT_PID_FILE.child" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "stop: rc=$rc log=$(cat "$INHIBIT_LOG") err=$ERR_TXT"
}
t_inhibitor_not_started_when_refused_or_none() {
  setup v; REFRESH_HZ= RELEASE_GATE_INHIBIT="bash $STUBS/inhibit.sh" gate; refused_rc=$rc
  [ "$refused_rc" = 2 ] && [ ! -e "$INHIBIT_PID_FILE" ] || { bad "${FUNCNAME[0]}" "refused run started it"; return; }
  setup v2; gate
  [ $rc -eq 0 ] && [ ! -e "$INHIBIT_PID_FILE" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc"
}
t_default_inhibitor_is_kde_inhibit_when_present() {
  setup w; unset RELEASE_GATE_INHIBIT; PATH="$STUBS/inh:$PATH" gate
  [ $rc -eq 0 ] && [ "$(cat "$INHIBIT_ARGS_FILE")" = "--power --screenSaver sleep infinity" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc args=$(cat "$INHIBIT_ARGS_FILE" 2>&1)"
}

# The reference tools are checked before the build: each way of being off the pins refuses with exit 2, names the tool
# with what was found and the pin, and points at scripts/bench-setup.sh.
t_refuses_reference_tools_off_the_pins() {
  local msg="" n=0 case_ want
  for case_ in "alacritty|alacritty: found 0.16.0, pinned $P_ALA" "hyperfine|hyperfine: found no version" "hyperfine-missing|hyperfine: missing" \
               "vtebench|vtebench: found commit 0123456789012345678901234567890123456789, pinned $P_VTE" "data-truncated|data: found 1000 bytes, pinned $P_SIZE" \
               "data-edited|data: found sha256 " "data-missing|data: missing"; do
    n=$((n+1)); setup "x$n"
    case "${case_%%|*}" in
      alacritty) stub_tool alacritty 0.16.0 ;;
      hyperfine) printf '#!/bin/sh\nexit 1\n' > "$BENCH_TOOLS/tools/bin/hyperfine" ;;
      hyperfine-missing) rm "$BENCH_TOOLS/tools/bin/hyperfine" ;;
      vtebench) echo 0123456789012345678901234567890123456789 > "$BENCH_TOOLS/vtebench/.git/head" ;;
      data-truncated) rm "$BENCH_TOOLS/spike-100mb.txt"; head -c 1000 "$TMP/data.txt" > "$BENCH_TOOLS/spike-100mb.txt" ;;
      data-edited) rm "$BENCH_TOOLS/spike-100mb.txt"; { head -c "$((P_SIZE - 1))" "$TMP/data.txt"; printf X; } > "$BENCH_TOOLS/spike-100mb.txt" ;;
      data-missing) rm "$BENCH_TOOLS/spike-100mb.txt" ;;
    esac
    want="${case_#*|}"; gate
    { refused && grep -qF "$want" <<<"$ERR_TXT" && grep -q 'scripts/bench-setup.sh' <<<"$ERR_TXT"; } || msg+=" [${case_%%|*} rc=$rc err=$ERR_TXT]"
  done
  [ -z "$msg" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$msg"
}
t_names_every_offending_tool_at_once() {
  setup y; stub_tool alacritty 0.16.0; rm "$BENCH_TOOLS/tools/bin/hyperfine"; gate
  refused && grep -q '^alacritty: ' <<<"$ERR_TXT" && grep -q '^hyperfine: ' <<<"$ERR_TXT" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc err=$ERR_TXT"
}
t_env_txt_names_the_reference_versions() {
  setup z; gate
  [ $rc -eq 0 ] && grep -qx "alacritty: $P_ALA" "$RUN/env.txt" && grep -qx "hyperfine: $P_HYP" "$RUN/env.txt" \
    && grep -qx "vtebench commit: $P_VTE" "$RUN/env.txt" && grep -qx "test file: $P_SIZE bytes, sha256 $P_SHA" "$RUN/env.txt" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc env=$(cat "$RUN/env.txt")"
}

SEAMS=(RELEASE_GATE_IDLE RELEASE_GATE_SLICE RELEASE_GATE_LATENCY RELEASE_GATE_DBUS RELEASE_GATE_DBUS_DAEMON RELEASE_GATE_BUILD RELEASE_GATE_PREFLIGHT GOVERNOR_FILE LOADAVG_FILE)

# Every knob set is written to env.txt as `knob: NAME=value` (quoted when it holds a space) and named on the summary's
# first line, a default value too; with none set both say so. The run keeps no bench-internal state from the caller.
t_knobs_are_recorded_and_named_in_the_summary() {
  local msg=""
  # The reference tools at the default place (<primary clone>/target/bench-tools, here the throwaway repo's own).
  setup ka; mv "$BENCH_TOOLS" "$R/target-tools"; mkdir -p "$R/target"; mv "$R/target-tools" "$R/target/bench-tools"; unset BENCH_TOOLS
  unset RELEASE_GATE_INHIBIT RELEASE_GATE_LOAD_WAIT; PATH="$STUBS/inh:$PATH" gate
  { [ $rc -eq 0 ] && grep -qx 'knobs: none set' "$RUN/env.txt" && [ "$(head -1 "$RUN/summary.txt")" = 'TEST RUN; knobs: none' ]; } \
    || msg+=" [none: rc=$rc env=$(grep -i knob "$RUN/env.txt") first=$(head -1 "$RUN/summary.txt")]"
  setup kb; CASES=scrolling ROUNDS=3 gate
  { [ $rc -eq 0 ] && grep -qx 'knob: CASES=scrolling' "$RUN/env.txt" && grep -qx 'knob: ROUNDS=3' "$RUN/env.txt" \
    && [ "$(head -1 "$RUN/summary.txt")" = "TEST RUN; knobs: BENCH_TOOLS=$BENCH_TOOLS CASES=scrolling RELEASE_GATE_INHIBIT=none RELEASE_GATE_LOAD_WAIT=0 ROUNDS=3" ]; } \
    || msg+=" [set: rc=$rc env=$(grep -i knob "$RUN/env.txt") first=$(head -1 "$RUN/summary.txt")]"
  setup kc; CASES='scrolling cat' gate
  { [ $rc -eq 0 ] && grep -qx "knob: CASES='scrolling cat'" "$RUN/env.txt" && head -1 "$RUN/summary.txt" | grep -qF "CASES='scrolling cat'"; } \
    || msg+=" [space: rc=$rc env=$(grep -i knob "$RUN/env.txt")]"
  setup ke; MAX_LOAD=1.0 RELEASE_GATE_LOAD_WAIT=300 gate  # documented defaults, set explicitly: still named
  { [ $rc -eq 0 ] && grep -qx 'knob: MAX_LOAD=1.0' "$RUN/env.txt" && grep -qx 'knob: RELEASE_GATE_LOAD_WAIT=300' "$RUN/env.txt" \
    && head -1 "$RUN/summary.txt" | grep -q ' MAX_LOAD=1.0 ' && head -1 "$RUN/summary.txt" | grep -qE ' RELEASE_GATE_LOAD_WAIT=300( |$)'; } \
    || msg+=" [default: rc=$rc env=$(grep -i knob "$RUN/env.txt") first=$(head -1 "$RUN/summary.txt")]"
  setup kd; BENCH_TAG=x OWNER_PID=1 JROOT=/nonexistent BENCH_HEADLESS=1 BENCH_NO_OUT=1 gate
  { [ $rc -eq 0 ] && ! cat "$STUB_ENV_DIR"/*.env | grep -qE '^(BENCH_TAG|OWNER_PID|JROOT|BENCH_HEADLESS|BENCH_NO_OUT)='; } \
    || msg+=" [internal: rc=$rc]"
  [ -z "$msg" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$msg"
}
# A seam replaces what is measured or judged: any one set (the empty string too) is refused, before the build, unless
# RELEASE_GATE_TEST is exactly 1.
t_seams_are_refused_without_the_test_flag() {
  local msg="" seam s n=0 v
  for seam in "${SEAMS[@]}"; do
    for v in "$STUBS/idle.sh" "" ; do
      n=$((n+1)); setup "sf$n"; unset RELEASE_GATE_TEST; for s in "${SEAMS[@]}"; do unset "$s"; done
      export "$seam=$v"; gate
      { refused && grep -qF "$seam" <<<"$ERR_TXT" && grep -qF RELEASE_GATE_TEST <<<"$ERR_TXT"; } || msg+=" [$seam='$v' rc=$rc err=$ERR_TXT]"
    done
  done
  setup sg; RELEASE_GATE_TEST=0 gate
  refused || msg+=" [RELEASE_GATE_TEST=0 rc=$rc]"
  [ -z "$msg" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$msg"
}
# With the flag, the run says so in env.txt (with each seam in use) and on the summary's first line.
t_test_run_is_labelled() {
  setup tr; gate
  { [ $rc -eq 0 ] && head -1 "$RUN/summary.txt" | grep -q '^TEST RUN' && grep -qx 'TEST RUN (RELEASE_GATE_TEST=1)' "$RUN/env.txt" \
    && grep -qx "seam: RELEASE_GATE_IDLE=$STUBS/idle.sh" "$RUN/env.txt" && grep -qx 'seam: RELEASE_GATE_PREFLIGHT=true' "$RUN/env.txt"; } \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc first=$(head -1 "$RUN/summary.txt") env=$(cat "$RUN/env.txt")"
}
# Run the real perf-latency.sh in R with a stub cargo (logging to $CARGO_LOG) and a stub probe at target/release (logging
# its argv to $PROBE_LOG), under a timeout, so nothing builds, opens a window or waits. Extra environment goes first.
latency() {
  local bin="$TMP/cargo-bin"
  mkdir -p "$bin" "$R/target/release" "$R/spike"
  printf '#!/bin/sh\necho "$*" >> "$CARGO_LOG"\n' > "$bin/cargo"; chmod +x "$bin/cargo"
  printf '#!/bin/sh\necho "$*" >> "$PROBE_LOG"\n' > "$R/target/release/latency-probe"; chmod +x "$R/target/release/latency-probe"
  export CARGO_LOG="$TMP/cargo.log" PROBE_LOG="$TMP/probe.log"; : > "$CARGO_LOG"; : > "$PROBE_LOG"
  ( cd "$R" && env "$@" PATH="$bin:$PATH" timeout 60 bash scripts/perf-latency.sh >"$T/lat.out" 2>"$T/lat.err" ); rc=$?
}
# The default build builds each app alone (one command in bench-common.sh, with --locked) and so does the latency
# script's jetty target: building them together unifies features and changes the binaries.
t_gate_and_latency_use_one_build_command() {
  local want pkg dir n msg="" bin="$TMP/cargo-bin"
  mkdir -p "$bin"; printf '#!/bin/sh\necho "$*" >> "$CARGO_LOG"\n' > "$bin/cargo"; chmod +x "$bin/cargo"
  want="$(cd "$HERE/scripts" && bash -c 'source ./install.sh; apps' | while read -r dir pkg; do echo "build --release --locked -p $pkg"; done)"
  n="$(wc -l <<<"$want")"
  export CARGO_LOG="$TMP/cargo.log"
  setup bc; unset RELEASE_GATE_BUILD; : > "$CARGO_LOG"; PATH="$bin:$PATH" gate
  { [ $rc -eq 0 ] && [ "$(cat "$CARGO_LOG")" = "$want" ]; } || msg+=" [gate rc=$rc log=$(cat "$CARGO_LOG")]"
  latency LATENCY_TARGET=jetty
  { [ "$(head -n "$n" "$CARGO_LOG")" = "$want" ] && [ "$(sed -n "$((n+1))p" "$CARGO_LOG")" = "build --release --locked -p jetty-latency-probe" ]; } \
    || msg+=" [latency log=$(cat "$CARGO_LOG")]"
  [ -z "$msg" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$msg"
}
# The latency gate measures the pinned Alacritty (BENCH_TOOLS), whatever the probe's preset would find; without the
# pinned tool it stops before building or running anything.
t_latency_gate_runs_the_pinned_alacritty() {
  local msg="" want
  setup lp; latency LATENCY_TARGET=spike
  want="compare alacritty spike --gate --alacritty $BENCH_TOOLS/tools/bin/alacritty --refresh-hz 120"
  { [ $rc -eq 0 ] && [ "$(cat "$PROBE_LOG")" = "$want" ]; } || msg+=" [rc=$rc probe argv=$(cat "$PROBE_LOG") want=$want]"
  rm "$BENCH_TOOLS/tools/bin/alacritty"; latency LATENCY_TARGET=spike
  { [ $rc -ne 0 ] && [ ! -s "$PROBE_LOG" ] && [ ! -s "$CARGO_LOG" ] && grep -qF "scripts/bench-setup.sh" "$T/lat.err"; } \
    || msg+=" [unpinned rc=$rc probe=$(cat "$PROBE_LOG") cargo=$(cat "$CARGO_LOG") err=$(cat "$T/lat.err")]"
  [ -z "$msg" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$msg"
}

for t in $(declare -F | awk '$3 ~ /^t_/ {print $3}'); do "$t"; done
echo "Passed: $PASS, Failed: $FAIL"
[ "$FAIL" -eq 0 ] || { echo "failed: ${FAILED[*]}"; exit 1; }
