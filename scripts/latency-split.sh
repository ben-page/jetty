#!/usr/bin/env bash
# Latency split: where a key's time to the screen goes. Two modes.
#
# Three stages (LOG... only): joins the latency trace's server and client lines by the update's `seq` and prints, per
# stage, the median and p95 in milliseconds with the sample count:
#   server  pushed - key        the router queued the key's bytes -> the session wrote the update that answered it
#   wire    received - pushed   written -> the client's connection reader had it
#   client  frame built - received   arrived -> the UI frame that applied it was built (where FrameDone is sent;
#                                     this is the end of the client's `ui`, before tessellation, paint, wgpu submit and present)
# The three stages do not cover two legs, and the output says so: "client input -> router" (the key is stamped when the
# server's router queues its bytes, after the client handled it) and "paint -> present -> compositor".
#
# Probe waterfall (--probe PROBELOG LOG, once per launch): the latency probe's samples anchor the trace. PROBELOG has one
# line per sample, `injected=<ns> seen=<ns>` (`seen=none` for a timeout), in the trace's clock. The probe waits for each
# key's pixels before the next key, so each key's trace lines fall inside its [injected, seen] window. For each sample
# it takes the first client `key_in` and the first server `key` inside the window, the server line's `seq`, and that
# `seq`'s first client `received`, `drawn` and `painted`, and splits the sample into seven hops:
#   delivered     key_in - injected     kernel, compositor, the client's wait for a frame
#   to router     key - key_in          the client handles the key and sends it; the router queues its bytes
#   server        pushed - key          as above
#   wire          received - pushed     as above
#   frame built   drawn - received      as above
#   painted       painted - drawn       tessellation and the frame's terminal paints
#   present+seen  seen - painted        submit, GPU, present, compositor, capture
# Per sample the hops sum to `seen - injected`, the probe's latency for it; the `total` line is that latency. A sample
# missing any stamp is counted as unmatched, a timeout as a timeout. A sample whose stamps are not in order
# (injected <= key_in <= key <= pushed <= received <= drawn <= painted <= seen) joined the wrong lines (say, a key that
# timed out reaching the server late, inside the next window) and is counted as out of order. None of these is split. --samples also prints one line
# per joined sample: `sample <launch>:<n> seq=<seq> hops_ns=<h1>,...,<h7> probe_ns=<seen - injected>`.
#
# Usage: scripts/latency-split.sh [--probe-p50 MS] LOG...
#        scripts/latency-split.sh [--samples] --probe PROBELOG LOG [--probe PROBELOG LOG]...
#   --probe-p50 MS  (three stages) also prints the remainder: the probe's p50 (ms) minus the sum of the stage medians.
#   Each LOG is one launch's server and client log together: the `jetty` latency-probe preset copies them to
#   target/gate/latency-trace/jetty-<n>.log and writes that launch's samples to probe-<n>.log beside it, so after a
#   probe run: scripts/latency-split.sh --probe target/gate/latency-trace/probe-1.log target/gate/latency-trace/jetty-1.log ...
#   The trace is written with JETTY_LATENCY_TRACE=1 (crates/jetty-server/src/latency.rs, crates/jetty-ui/src/latency.rs):
#     server: ... jetty_latency: key answered t=<terminal> seq=<seq> key=<ns> queued=<ns> pushed=<ns>
#     client: ... jetty_latency: key in key_in=<ns>
#     client: ... jetty_latency: update drawn seq=<seq> received=<ns> drawn=<ns>
#     client: ... jetty_latency: update painted seq=<seq> painted=<ns>
#   Stamps are CLOCK_MONOTONIC nanoseconds, comparable across the processes. `seq` counts from 1 in every launch,
#   so lines join only within one LOG; the first client line of a `seq` counts. In the three stages every stage is taken
#   over the joined keys; a key without a client line (its frame never drawn, or the log cut short) is counted but not split.
#   Three stages print `latency-split: J of K keys joined (N logs)`, then one line per stage:
#     server  pushed - key       n=3 p50=2.000 ms p95=3.000 ms
#   then the line naming the two legs not covered, and with --probe-p50 the remainder line.
#   The waterfall prints `latency-split: J of K probe samples joined (N launches)`, then
#   `latency-split: unmatched U (a trace stamp missing), timeouts T (no change seen)`,
#   `latency-split: out of order O (a stamp before the one it follows; not split)`, then one line per hop and `total`.
#   The median of an even count is the mean of the middle two; p95 is the nearest rank (ceil(0.95 n)). Hop medians need
#   not add up to the total's median; each sample's hops do add up to its latency.
# Exit:  0 printed · 1 no key (or probe sample) joined · 2 usage error or an unreadable LOG
set -euo pipefail

usage() {
  echo "usage: scripts/latency-split.sh [--probe-p50 MS] LOG..." >&2
  echo "       scripts/latency-split.sh [--samples] --probe PROBELOG LOG [--probe PROBELOG LOG]..." >&2
  exit 2
}
PROBE_P50=""; SAMPLES=0; PAIRS=()
while [ $# -gt 0 ]; do
  case "$1" in
    --probe-p50) [ $# -ge 2 ] && [[ "$2" =~ ^[0-9]+([.][0-9]+)?$ ]] || usage; PROBE_P50="$2"; shift 2 ;;
    --probe) [ $# -ge 3 ] || usage; PAIRS+=("$2" "$3"); shift 3 ;;
    --samples) SAMPLES=1; shift ;;
    --) shift; break ;;
    -*) usage ;;
    *) break ;;
  esac
done
if [ ${#PAIRS[@]} -gt 0 ]; then
  # The waterfall: pairs only; the probe's samples replace --probe-p50.
  [ $# -eq 0 ] && [ -z "$PROBE_P50" ] || usage
  set -- "${PAIRS[@]}"
else
  [ $# -gt 0 ] && [ "$SAMPLES" -eq 0 ] || usage
fi
for log in "$@"; do
  [ -f "$log" ] && [ -r "$log" ] || { echo "latency-split: cannot read $log" >&2; exit 2; }
done

# The waterfall of one launch: PROBELOG $1, LOG $2, launch number $3. Prints `h <hop 1-8> <ns>` per joined sample and
# hop (8 is the total), `e <sample line>` per joined sample, then `c <samples> <joined> <unmatched> <timeouts>
# <out of order>`.
waterfall() {
  awk -v probe="$1" -v launch="$3" '
    function field(name) {
      if (match($0, "(^| )" name "=-?[0-9]+")) { s = substr($0, RSTART, RLENGTH); sub(/^ /, "", s); return substr(s, length(name) + 2) }
      return ""
    }
    # The index of the smallest of the n values in list that lies in [lo, hi], or 0 if none does. (Stamps are
    # kept by index, never used as array subscripts: some awks turn large numbers into "%.6g" subscripts.)
    function first_in(list, n, lo, hi,    i, best) {
      best = 0
      for (i = 1; i <= n; i++) if (list[i] >= lo && list[i] <= hi && (best == 0 || list[i] < list[best])) best = i
      return best
    }
    { gsub(/\033\[[0-9;]*m/, "") }
    !/jetty_latency/ { next }
    {
      ki = field("key_in"); if (ki != "") { keyins[++nk] = ki + 0; next }
      seq = field("seq"); if (seq == "") next
      key = field("key"); pushed = field("pushed"); received = field("received"); drawn = field("drawn"); painted = field("painted")
      if (key != "" && pushed != "") { keys[++ns] = key + 0; kseq[ns] = seq; kpushed[ns] = pushed + 0 }
      else if (received != "" && drawn != "") { if (!(seq in crecv)) { crecv[seq] = received + 0; cdrawn[seq] = drawn + 0 } }
      else if (painted != "") { if (!(seq in cpaint)) cpaint[seq] = painted + 0 }
    }
    END {
      while ((got = (getline line < probe)) > 0) {
        if (line !~ /^injected=[0-9]+ seen=/) continue
        samples++
        split(line, f, /[ =]/); inj = f[2] + 0
        if (f[4] !~ /^[0-9]+$/) { timeouts++; continue }
        seen = f[4] + 0
        ki = first_in(keyins, nk, inj, seen); k = first_in(keys, ns, inj, seen)
        if (ki == 0 || k == 0) { unmatched++; continue }
        seq = kseq[k]
        if (!(seq in crecv) || !(seq in cpaint)) { unmatched++; continue }
        t[1] = keyins[ki]; t[2] = keys[k]; t[3] = kpushed[k]; t[4] = crecv[seq]; t[5] = cdrawn[seq]; t[6] = cpaint[seq]; t[7] = seen
        # A stamp before the one it follows means the window caught the wrong line (say, a timed-out key reaching
        # the server late, inside the next window): such a sample is counted, not split.
        ordered = 1; prev = inj
        for (i = 1; i <= 7; i++) { if (t[i] < prev) ordered = 0; prev = t[i] }
        if (!ordered) { disordered++; continue }
        joined++
        hops = ""; prev = inj
        for (i = 1; i <= 7; i++) { printf "h %d %.0f\n", i, t[i] - prev; hops = hops (i > 1 ? "," : "") sprintf("%.0f", t[i] - prev); prev = t[i] }
        printf "h 8 %.0f\n", seen - inj
        printf "e sample %d:%d seq=%s hops_ns=%s probe_ns=%.0f\n", launch, samples, seq, hops, seen - inj
      }
      if (got < 0) { print "latency-split: cannot read " probe > "/dev/stderr"; exit 2 }
      print "c", samples + 0, joined + 0, unmatched + 0, timeouts + 0, disordered + 0
    }
  ' "$2"
}

if [ ${#PAIRS[@]} -gt 0 ]; then
  OUT_ALL="$(mktemp)"; trap 'rm -f "$OUT_ALL"' EXIT
  launch=0
  while [ $# -gt 0 ]; do
    launch=$((launch + 1)); waterfall "$1" "$2" "$launch" >> "$OUT_ALL"; shift 2
  done
  read -r samples joined unmatched timeouts disordered < <(awk '$1 == "c" { s += $2; j += $3; u += $4; t += $5; o += $6 } END { print s + 0, j + 0, u + 0, t + 0, o + 0 }' "$OUT_ALL")
  if [ "$joined" -eq 0 ]; then
    echo "latency-split: no probe sample joined ($samples samples in $launch launch$([ "$launch" -eq 1 ] || echo es); unmatched $unmatched, out of order $disordered, timeouts $timeouts)" >&2
    exit 1
  fi
  if [ "$SAMPLES" -eq 1 ]; then awk '$1 == "e" { sub(/^e /, ""); print }' "$OUT_ALL"; fi
  echo "latency-split: $joined of $samples probe samples joined ($launch launch$([ "$launch" -eq 1 ] || echo es))"
  echo "latency-split: unmatched $unmatched (a trace stamp missing), timeouts $timeouts (no change seen)"
  echo "latency-split: out of order $disordered (a stamp before the one it follows; not split)"
  awk '$1 == "h" { print $2, $3 }' "$OUT_ALL" | sort -k1,1n -k2,2n | awk '
    function report(hop,    rank, mid) {
      if (n == 0) return
      mid = (n % 2) ? v[(n + 1) / 2] : (v[n / 2] + v[n / 2 + 1]) / 2
      rank = int((95 * n + 99) / 100)
      printf "%-13s %-19s n=%d p50=%.3f ms p95=%.3f ms\n", name[hop], span[hop], n, mid / 1e6, v[rank] / 1e6
    }
    BEGIN {
      name[1] = "delivered";    span[1] = "key_in - injected"
      name[2] = "to router";    span[2] = "key - key_in"
      name[3] = "server";       span[3] = "pushed - key"
      name[4] = "wire";         span[4] = "received - pushed"
      name[5] = "frame built";  span[5] = "drawn - received"
      name[6] = "painted";      span[6] = "painted - drawn"
      name[7] = "present+seen"; span[7] = "seen - painted"
      name[8] = "total";        span[8] = "seen - injected"
    }
    $1 != hop { report(hop); hop = $1; n = 0 }
    { v[++n] = $2 }
    END { report(hop) }
  '
  exit 0
fi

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
