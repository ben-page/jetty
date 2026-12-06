#!/usr/bin/env bash
# Helper for hyperfine --prepare: starts a spike server `NAME -- CMD...` that outlives this
# script, and returns once it is listening.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/bench-common.sh"
name=$1
shift
wait_own_gone spike-server 10
setsid "$SPIKE_SERVER" --socket "$name" -- "$@" >/dev/null 2>&1 &
for _ in $(seq 1 100); do
  listening_unix "@$name" && exit 0
  sleep 0.05
done
echo "spike-server did not start listening on @$name" >&2
exit 1
