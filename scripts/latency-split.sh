#!/usr/bin/env bash
# Latency split: where a key's time to the screen goes. Joins the latency trace's server and client lines by the
# update's `seq` and prints, per stage, the median and p95 in milliseconds with the sample count:
#   server  pushed - key        the router queued the key's bytes -> the session wrote the update that answered it
#   wire    received - pushed   written -> the client's connection reader had it
#   client  frame built - received   arrived -> the UI frame that applied it was built (where FrameDone is sent;
#                                     this is the end of the client's `ui`, before tessellation, paint, wgpu submit and present)
# The three stages do not cover two legs, and the output says so: "client input -> router" (the key is stamped when the
# server's router queues its bytes, after the client handled it) and "paint -> present -> compositor".
# Usage: scripts/latency-split.sh [--probe-p50 MS] LOG...
#   --probe-p50 MS  also prints the remainder: the probe's p50 (ms) minus the sum of the three stage medians.
#   Each LOG is one launch's server and client log together: the `jetty` latency-probe preset copies them to
#   target/gate/latency-trace/jetty-<n>.log, so after a probe run: scripts/latency-split.sh target/gate/latency-trace/*
#   The trace is written with JETTY_LATENCY_TRACE=1 (crates/jetty-server/src/latency.rs, crates/jetty-ui/src/latency.rs):
#     server: ... jetty_latency: key answered t=<terminal> seq=<seq> key=<ns> queued=<ns> pushed=<ns>
#     client: ... jetty_latency: update drawn seq=<seq> received=<ns> drawn=<ns>
#   Stamps are CLOCK_MONOTONIC nanoseconds, comparable across the two processes. `seq` counts from 1 in every launch,
#   so lines join only within one LOG; the first client line of a `seq` counts. Every stage is taken over the joined
#   keys; a key without a client line (its frame never drawn, or the log cut short) is counted but not split.
#   Prints `latency-split: J of K keys joined (N logs)`, then one line per stage:
#     server  pushed - key       n=3 p50=2.000 ms p95=3.000 ms
#   then the line naming the two legs not covered, and with --probe-p50 the remainder line.
#   The median of an even count is the mean of the middle two; p95 is the nearest rank (ceil(0.95 n)).
# Exit:  0 printed · 1 no key joined · 2 usage error or an unreadable LOG
set -euo pipefail

usage() { echo "usage: scripts/latency-split.sh [--probe-p50 MS] LOG..." >&2; exit 2; }
PROBE_P50=""
if [ "${1:-}" = "--probe-p50" ]; then
  [ $# -ge 2 ] && [[ "$2" =~ ^[0-9]+([.][0-9]+)?$ ]] || usage
  PROBE_P50="$2"; shift 2
fi
[ $# -gt 0 ] || usage
for log in "$@"; do
  [ -f "$log" ] && [ -r "$log" ] || { echo "latency-split: cannot read $log" >&2; exit 2; }
done

# One line `0 <keys> <joined> <logs>`, then `<stage 1-3> <ns>` per joined key and stage.
samples() {
  awk '
    function field(name) {
      if (match($0, "(^| )" name "=-?[0-9]+")) { s = substr($0, RSTART, RLENGTH); sub(/^ /, "", s); return substr(s, length(name) + 2) }
      return ""
    }
    BEGIN { logs = ARGC - 1 }
    { gsub(/\033\[[0-9;]*m/, "") }
    !/jetty_latency/ { next }
    {
      seq = field("seq"); if (seq == "") next
      key = field("key"); pushed = field("pushed"); received = field("received"); drawn = field("drawn")
      if (key != "" && pushed != "") { keys++; kfile[keys] = FILENAME; kseq[keys] = seq; kkey[keys] = key; kpushed[keys] = pushed }
      else if (received != "" && drawn != "" && !((FILENAME, seq) in crecv)) { crecv[FILENAME, seq] = received; cdrawn[FILENAME, seq] = drawn }
    }
    END {
      joined = 0
      for (i = 1; i <= keys; i++) {
        c = kfile[i] SUBSEP kseq[i]
        if (!(c in crecv)) continue
        joined++
        print 1, kpushed[i] - kkey[i]
        print 2, crecv[c] - kpushed[i]
        print 3, cdrawn[c] - crecv[c]
      }
      print 0, keys + 0, joined, logs + 0
    }
  ' "$@"
}

samples "$@" | sort -k1,1n -k2,2n | awk -v probe="$PROBE_P50" '
  function report(stage,    rank, mid) {
    if (n == 0) return
    mid = (n % 2) ? v[(n + 1) / 2] : (v[n / 2] + v[n / 2 + 1]) / 2
    sum += mid
    rank = int((95 * n + 99) / 100)
    printf "%-7s %-24s n=%d p50=%.3f ms p95=%.3f ms\n", name[stage], span[stage], n, mid / 1e6, v[rank] / 1e6
  }
  BEGIN {
    name[1] = "server"; span[1] = "pushed - key"
    name[2] = "wire";   span[2] = "received - pushed"
    name[3] = "client"; span[3] = "frame built - received"
  }
  $1 == 0 {
    if ($3 == 0) { print "latency-split: no key joined (" $2 " keys in " $4 " log" ($4 == 1 ? "" : "s") ")" > "/dev/stderr"; failed = 1; exit 1 }
    printf "latency-split: %d of %d keys joined (%d log%s)\n", $3, $2, $4, ($4 == 1 ? "" : "s")
    next
  }
  $1 != stage { report(stage); stage = $1; n = 0 }
  { v[++n] = $2 }
  END {
    if (failed) exit 1
    report(stage)
    print "latency-split: not covered: client input -> router; paint -> present -> compositor"
    if (probe != "") printf "remainder probe p50 - stages    %.3f ms (probe p50 %.3f ms - stage medians %.3f ms)\n", probe - sum / 1e6, probe, sum / 1e6
  }
'
