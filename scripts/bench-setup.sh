#!/usr/bin/env bash
# Installs the pinned reference tools the benchmarks and the release gate compare against: Alacritty, hyperfine,
# vtebench and the 100 MB test file (`cat`'s input). The pins (versions, vtebench's commit, the file's size and sha256)
# live in bench-common.sh; so does the layout of BENCH_TOOLS.
# Usage: scripts/bench-setup.sh        (about as long as compiling Alacritty; run it once, again after a pin changes)
# Environment: BENCH_TOOLS  where everything goes (default: <primary clone>/target/bench-tools, shared by every worktree)
# Idempotent: a tool already on its pin is left alone (no cargo or git call); a missing or off-pin one is replaced.
# Writes only under BENCH_TOOLS, except cargo's own registry and download cache under CARGO_HOME, which is cargo's
# business. Needs cargo, git, python3 and network access to crates.io and github.com. spike/ is not touched.
# Exit: 0 every tool on its pin · non-zero an install failed, or a tool is still off its pin afterwards.
set -euo pipefail
export BENCH_HEADLESS=1 BENCH_NO_OUT=1
source "$(dirname "${BASH_SOURCE[0]}")/bench-common.sh"

# make_data FILE: the test file, byte for byte what spike/bench/common.sh's gen_data writes (104857662 bytes).
make_data() {
  python3 -I - "$1" <<'PY'
import sys
out = open(sys.argv[1], "w")
i, size = 0, 0
while size < 100 * 1024 * 1024:
    line = f"\x1b[{31 + i % 7}mline {i:08}\x1b[0m the quick brown fox jumps over the lazy dog 0123456789 \x1b[1mbold\x1b[0m\n"
    out.write(line); size += len(line); i += 1
PY
}

# off_pin TOOL: true when pin_status reports a problem for TOOL.
off_pin() { [ -n "$(pin_status "$1")" ]; }

mkdir -p "$BENCH_TOOLS"
# Cargo and rustup read the working directory's settings. The default BENCH_TOOLS is inside this repository, so they
# find its rust-toolchain.toml there: the pinned tools build with the repository's toolchain, the
# same on every run. A BENCH_TOOLS outside the repository uses the default toolchain instead.
cd "$BENCH_TOOLS"

for tool in alacritty hyperfine; do
  if off_pin "$tool"; then
    var="PIN_${tool^^}"
    echo "bench-setup: installing $tool ${!var}" >&2
    cargo install --locked --root "$BENCH_TOOLS/tools" --version "=${!var}" "$tool"
  fi
done

if off_pin vtebench; then
  if [ "$(vte_head)" != "$PIN_VTEBENCH" ]; then
    echo "bench-setup: fetching vtebench $PIN_VTEBENCH" >&2
    rm -rf "$VTE_DIR"
    mkdir -p "$VTE_DIR"
    git -C "$VTE_DIR" init -q
    git -C "$VTE_DIR" remote add origin "$PIN_VTEBENCH_URL"
    git -C "$VTE_DIR" fetch -q --depth 1 origin "$PIN_VTEBENCH"
    git -C "$VTE_DIR" checkout -q FETCH_HEAD
  fi
  echo "bench-setup: building vtebench" >&2
  # BENCH_TOOLS sits under a repository's target/, inside that repository's cargo workspace; an empty [workspace] table
  # makes vtebench its own root. The checkout stays at the pinned commit.
  grep -qx '\[workspace\]' "$VTE_DIR/Cargo.toml" || printf '\n[workspace]\n' >>"$VTE_DIR/Cargo.toml"
  cargo build --release --locked --manifest-path "$VTE_DIR/Cargo.toml" --target-dir "$VTE_DIR/target"
fi

if off_pin data; then
  echo "bench-setup: writing the test file" >&2
  make_data "$DATA.tmp"
  mv "$DATA.tmp" "$DATA"
fi

if ! check_pins; then
  echo "bench-setup: the tools above are still off their pins" >&2
  exit 1
fi
echo "bench-setup: reference tools are on their pins in $BENCH_TOOLS"
