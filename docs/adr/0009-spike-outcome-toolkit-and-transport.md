# 0009. Spike outcome: egui confirmed; client/server transport must be optimized

- Status: Accepted
- Date: 2026-12-05
- Deciders: Claude session (per spec §10 exit rules); results in `docs/superpowers/spike/2026-12-v0-results.md`

## Context
ADR-0002 (egui + own renderer) was provisional until the v0 performance spike measured the renderer, the toolkit and the IPC hop separately against spec §6.

## Decision
- **egui is confirmed.** Toolkit cost was 0.16–0.25 ms median per frame, with 0% idle CPU. ADR-0002 is now Accepted.
- **Our wgpu renderer is confirmed**, at about 5 µs per changed row. Ligature shaping must be cached (naive per-row shaping costs about 1 ms per row).
- **The transport stays as the local socket** (`interprocess` crate), with the client/server split from ADR-0001 kept. The spike's misses on dense output and scrolling (vtebench) come from the server pipeline and the update transport, so per §10 the v1 server-core plan must add:
  - pull-based pacing, where the client asks for the next update when it's ready to draw;
  - cell-level diffs with compact encoding;
  - update encoding moved off the PTY-parse thread;
  - allocation-free PTY buffers;
  - vtebench as a performance gate.
- `postcard` framing is kept for now. The message *shape* changes (diffs, pacing) are decided in the server-core plan.
- No §6 target is relaxed. If the socket mode still misses after the optimizations, the owner decides.

## Consequences
The server-core plan carries a performance gate. Typing latency is still unmeasured and needs an owner session (Typometer under XWayland).
