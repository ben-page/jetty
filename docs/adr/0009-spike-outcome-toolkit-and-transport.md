# 0009. Spike outcome: keep egui and client/server; latency pending; server core needs profiling

- Status: Accepted for throughput and idle. Toolkit confirmation for **latency is pending** an owner session; this ADR is updated when it runs.
- Date: 2026-12-05
- Deciders: Claude session (per spec §10 exit rules); results in `docs/superpowers/spike/2026-12-v0-results.md`

## Context
ADR-0002 (egui plus our own renderer) was provisional until the v0 spike measured the renderer, the toolkit and the IPC hop against spec §6. The first draft of this ADR attributed the misses to the IPC transport. A code review showed that attribution wasn't supported. A rerun with committed scripts, where vtebench starts only after the client attaches, changed it.

## Decision
- **egui stays.**
  - It isn't implicated in any throughput or idle result: 0% idle CPU, and the `cat` 100 MB target is met.
  - Its effect on keystroke latency is **unmeasured**. ADR-0002 is confirmed for throughput and idle only, until the Typometer session.
- **Our wgpu renderer stays.**
  - CPU-side `prepare` costs about 5 µs per changed row.
  - Ligature shaping must be cached: naive per-row shaping costs about 1 ms per row.
  - The glyph atlas must upload only the changed sub-rectangles.
- **The client/server split (ADR-0001) and the `interprocess` local socket stay.** The link costs about 5 points on vtebench `scrolling` and nothing measurable elsewhere.
- **The remaining miss is vtebench `scrolling` at 71–76%, and it appears headless too.** So its main cause is the server terminal core.
  - The v1 server-core plan must **profile first** (`perf`, quiet machine, `performance` governor), then optimize.
  - vtebench is a gate in that plan.
- **Hard requirement:** PTY input is written on its own thread, never on the thread that drains PTY output. A deadlock was found and fixed in the spike.
- `postcard` framing is kept for now. Message shape (diffs, pacing) is decided in the server-core plan, informed by profiling.
- **No §6 target is relaxed.** If `scrolling` still misses after optimization, the owner decides.

## Consequences
- The server-core plan starts with a profiling task and carries a vtebench performance gate.
- Typing latency needs an owner session before toolkit confirmation is final.
