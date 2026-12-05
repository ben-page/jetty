# Shared paths for the spike benchmarks. Source from the other scripts.
set -euo pipefail
SPIKE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BENCH="$SPIKE/target/bench"
TOOLS="$BENCH/tools/bin"
CLIENT="$SPIKE/target/release/spike_client"
SERVER="$SPIKE/target/release/spike-server"
ALACRITTY="$TOOLS/alacritty"
HYPERFINE="$TOOLS/hyperfine"
DATA="$BENCH/spike-100mb.txt"
mkdir -p "$BENCH"

gen_data() {
  [ -f "$DATA" ] && return
  python3 - "$DATA" <<'PY'
import sys
out = open(sys.argv[1], "w")
i, size = 0, 0
while size < 100 * 1024 * 1024:
    line = f"\x1b[{31 + i % 7}mline {i:08}\x1b[0m the quick brown fox jumps over the lazy dog 0123456789 \x1b[1mbold\x1b[0m\n"
    out.write(line); size += len(line); i += 1
PY
}

# CPU seconds (user+sys) consumed so far by a PID.
cpu_secs() {
  local hz; hz=$(getconf CLK_TCK)
  awk -v hz="$hz" '{ print ($14 + $15) / hz }' "/proc/$1/stat"
}

rss_kb() { awk '/VmRSS/ { print $2 }' "/proc/$1/status"; }
