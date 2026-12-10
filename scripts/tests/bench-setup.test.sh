#!/usr/bin/env bash
# Tests for scripts/bench-setup.sh, with stand-in `cargo` and `git` that log their arguments and never touch the
# network. The test file is made by the script's own generator (python3, no network) and checked against the pin.
# Run: bash scripts/tests/bench-setup.test.sh   (prints PASS/FAIL per test and `Passed: N, Failed: M`; exits non-zero on any failure)
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0; FAILED=()
SYS_PATH="/usr/local/bin:/usr/bin:/bin"
REAL_GIT="$(command -v git)"

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }
inside() { case "${1:-}" in "$TMP"/?*) ;; *) echo "ABORT: path '${1:-}' is empty or outside $TMP" >&2; exit 99 ;; esac; }

# The pins, read from bench-common.sh itself so the tests follow a pin change.
pin() { grep -E "^$1=" "$HERE/scripts/bench-common.sh" | head -1 | cut -d= -f2; }
P_ALA="$(pin PIN_ALACRITTY)"; P_HYP="$(pin PIN_HYPERFINE)"; P_VTE="$(pin PIN_VTEBENCH)"; P_URL="$(pin PIN_VTEBENCH_URL)"

# A fresh sandbox D: a copy of the scripts in a throwaway repo ($D/repo), the stand-ins in $D/bin, BENCH_TOOLS in $D/tools
# and $D/calls.log, one line per cargo or git call. The stand-in cargo `install --root R NAME --version V` writes
# R/bin/NAME, a script that prints `NAME <V without =>`; `build` writes <manifest dir>/target/release/vtebench. The
# stand-in git keeps a checkout's state under <dir>/.git (init, remote, fetch SHA, checkout FETCH_HEAD, rev-parse HEAD);
# `rev-parse HEAD`, a read, is not logged; any other call (the scripts' own repository lookups) goes to the real git.
sandbox() {
  D="$TMP/$1"; inside "$D"; mkdir -p "$D/bin" "$D/repo" "$D/tools" "$D/home"; : >"$D/calls.log"
  "$REAL_GIT" -C "$D/repo" init -q -b main; cp -r "$HERE/scripts" "$D/repo/"; rm -rf "$D/repo/scripts/tests"
  cat >"$D/bin/cargo" <<STUB
#!/bin/bash
echo "cargo \$*" >>"$D/calls.log"
case "\$1" in
  install)
    root=""; name=""; ver=""; shift
    while [ \$# -gt 0 ]; do
      case "\$1" in
        --root) root="\$2"; shift 2 ;;
        --version) ver="\${2#=}"; shift 2 ;;
        --*) shift ;;
        *) name="\$1"; shift ;;
      esac
    done
    mkdir -p "\$root/bin"; printf '#!/bin/sh\necho "%s %s"\n' "\$name" "\$ver" >"\$root/bin/\$name"; chmod +x "\$root/bin/\$name" ;;
  build)
    while [ \$# -gt 0 ]; do [ "\$1" = --manifest-path ] && m="\$2"; shift; done
    mkdir -p "\$(dirname "\$m")/target/release"; printf '#!/bin/sh\n' >"\$(dirname "\$m")/target/release/vtebench"
    chmod +x "\$(dirname "\$m")/target/release/vtebench" ;;
esac
exit 0
STUB
  cat >"$D/bin/git" <<STUB
#!/bin/bash
dir=""; args=("\$@")
[ "\${1:-}" = -C ] && { dir="\$2"; shift 2; }
case "\${1:-}" in
  init|remote|fetch|checkout|rev-parse) ;;
  *) exec "$REAL_GIT" "\${args[@]}" ;;
esac
if [ "\$1" = rev-parse ] && [ "\${2:-}" != HEAD ]; then exec "$REAL_GIT" "\${args[@]}"; fi
[ "\$1" = rev-parse ] || echo "git \${args[*]}" >>"$D/calls.log"
case "\$1" in
  init) mkdir -p "\$dir/.git" ;;
  fetch) echo "\${@: -1}" >"\$dir/.git/fetched" ;;
  checkout) cp "\$dir/.git/fetched" "\$dir/.git/head"; mkdir -p "\$dir/benchmarks/cat"; printf '[package]\\nname = "vtebench"\\n' >"\$dir/Cargo.toml" ;;
  rev-parse) cat "\$dir/.git/head" 2>/dev/null || exit 128 ;;
esac
exit 0
STUB
  chmod +x "$D/bin/cargo" "$D/bin/git"
}
# Runs bench-setup.sh from the sandbox repo with only the stand-ins and system tools on PATH.
setup_run() {
  out="$(cd "$D/repo" && env -i PATH="$D/bin:$SYS_PATH" HOME="$D/home" TMPDIR="$D/home" BENCH_TOOLS="$D/tools" \
    GIT_CEILING_DIRECTORIES="$TMP" timeout 120 bash scripts/bench-setup.sh 2>&1 </dev/null)"; rc=$?
}
# Every file under $1 as a sorted `path size` list, for a before/after comparison.
snapshot() { (cd "$1" && find . -type f -printf '%p %s\n' | sort); }

t_installs_exactly_the_pins_locked() {
  sandbox a; setup_run
  want="cargo install --locked --root $D/tools/tools --version =$P_ALA alacritty
cargo install --locked --root $D/tools/tools --version =$P_HYP hyperfine
git -C $D/tools/vtebench init -q
git -C $D/tools/vtebench remote add origin $P_URL
git -C $D/tools/vtebench fetch -q --depth 1 origin $P_VTE
git -C $D/tools/vtebench checkout -q FETCH_HEAD
cargo build --release --locked --manifest-path $D/tools/vtebench/Cargo.toml --target-dir $D/tools/vtebench/target"
  got="$(grep -E '^(cargo|git) ' "$D/calls.log")"
  size="$(stat -c %s "$D/tools/spike-100mb.txt" 2>/dev/null)"; sum="$(sha256sum "$D/tools/spike-100mb.txt" 2>/dev/null | cut -d' ' -f1)"
  [ $rc -eq 0 ] && [ "$got" = "$want" ] && [ "$("$D/tools/tools/bin/alacritty" --version)" = "alacritty $P_ALA" ] \
    && [ "$(grep -cx '\[workspace\]' "$D/tools/vtebench/Cargo.toml")" = 1 ] \
    && [ "$size" = "$(pin PIN_DATA_SIZE)" ] && [ "$sum" = "$(pin PIN_DATA_SHA256)" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc size=$size sum=$sum calls=$got out=$out"
}
t_second_run_does_nothing() {
  sandbox b; setup_run; first=$rc; : >"$D/calls.log"; before="$(snapshot "$D/tools")"; setup_run
  [ $first -eq 0 ] && [ $rc -eq 0 ] && [ ! -s "$D/calls.log" ] && [ "$(snapshot "$D/tools")" = "$before" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc calls=$(cat "$D/calls.log") out=$out"
}
t_wrong_version_present_is_replaced() {
  sandbox c; setup_run; first=$rc
  # An older hyperfine, and a data file of the right size and wrong content: only those two are redone.
  printf '#!/bin/sh\necho "hyperfine 1.0.0"\n' >"$D/tools/tools/bin/hyperfine"
  head -c "$(pin PIN_DATA_SIZE)" /dev/zero >"$D/tools/spike-100mb.txt"; : >"$D/calls.log"; setup_run
  want="cargo install --locked --root $D/tools/tools --version =$P_HYP hyperfine"
  [ $first -eq 0 ] && [ $rc -eq 0 ] && [ "$(grep -E '^(cargo|git) ' "$D/calls.log")" = "$want" ] \
    && [ "$("$D/tools/tools/bin/hyperfine" --version)" = "hyperfine $P_HYP" ] \
    && [ "$(sha256sum "$D/tools/spike-100mb.txt" | cut -d' ' -f1)" = "$(pin PIN_DATA_SHA256)" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc calls=$(cat "$D/calls.log") out=$out"
}
t_other_vtebench_commit_is_replaced() {
  sandbox d; setup_run; first=$rc
  echo 0123456789012345678901234567890123456789 >"$D/tools/vtebench/.git/head"; : >"$D/calls.log"; setup_run
  [ $first -eq 0 ] && [ $rc -eq 0 ] && grep -q "fetch -q --depth 1 origin $P_VTE" "$D/calls.log" \
    && [ "$(cat "$D/tools/vtebench/.git/head")" = "$P_VTE" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc calls=$(cat "$D/calls.log") out=$out"
}
t_writes_nothing_outside_bench_tools() {
  sandbox e; before="$(snapshot "$D/repo"; snapshot "$D/home")"; setup_run
  after="$(snapshot "$D/repo"; snapshot "$D/home")"
  # The repo has no target/ and the home no cargo state: the stand-in cargo and the script wrote only under tools/.
  [ $rc -eq 0 ] && [ -s "$D/tools/spike-100mb.txt" ] && [ "$before" = "$after" ] && [ ! -e "$D/repo/target" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out diff=$(diff <(echo "$before") <(echo "$after"))"
}
t_failed_install_exits_nonzero_naming_the_tool() {
  sandbox f; printf '#!/bin/sh\nexit 101\n' >"$D/bin/cargo"; setup_run
  [ $rc -ne 0 ] && grep -q 'alacritty' <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}

for t in $(declare -F | awk '$3 ~ /^t_/ {print $3}'); do "$t"; done
echo "Passed: $PASS, Failed: $FAIL"
[ "$FAIL" -eq 0 ] || { echo "failed: ${FAILED[*]}"; exit 1; }
