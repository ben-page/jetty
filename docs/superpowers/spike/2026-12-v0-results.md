# V0 Performance Spike — Results

Date: 2026-12-05 · Plan: `docs/superpowers/plans/2026-12-05-v0-performance-spike.md` (retired; in git history) · Spec §6, §10
Revised after the final code review: attribution corrected, the `select!` effect marked unmeasured, memory budgets re-derived, and the vtebench numbers rerun with committed scripts.

## Conditions (read before trusting any number)

- **Machine:** Ryzen AI MAX+ PRO 395 (32 threads), KDE Plasma on Wayland, CachyOS. Window scale 1.5.
- **CPU governor:** `powersave`; platform profile `balanced` (couldn't be changed without sudo).
- **Load:** unrelated work kept the machine **heavily loaded** throughout: load average 9–26 for most runs, and **37–75 during the final vtebench rerun**. Absolute times drifted by up to 2× between sessions.
- **Method:** relative numbers from **interleaved** rounds in the same session are the evidence. Absolute numbers aren't. A quiet-machine rerun is owed (see "Still open").
- **Reference terminal:** Alacritty 0.17.0, built with `cargo install` (default release profile, the same as the spike).
- **Grid size:** spike 103×28. In the interleaved runs Alacritty was forced to 103×28 too.

## How to reproduce

Everything runs from `spike/`; see `spike/bench/README.md`.
- **Throughput:** `bench/throughput.sh`
- **Idle CPU:** `bench/idle.sh`
- **Memory:** `bench/memory.sh`
- **vtebench:** `ROUNDS=3 MAX_SECS=3 bench/vtebench_interleaved.sh` produces the table below. Both vtebench scripts now start the benchmark only after the client has attached and sized the grid.
- **Headless baselines:** `cargo run --release -p spike_server --example parse_bench` and `--example scroll_bench`.

## Results against the §6 targets

| Metric | Target | Alacritty | Spike in-process | Spike socket | Spike headless (server, no client) | Verdict |
|---|---|---|---|---|---|---|
| `cat` 100 MB, wall time (hyperfine, 5 runs) | ≥80% | 952 ms | 1126 ms (**85%**) | 1088 ms (**88%**)¹ | — | ✅ pass |
| vtebench `dense_cells` (interleaved, 3 rounds) | ≥80% | 12 ms | 9 ms (133%) | 11 ms (109%) | 10 ms (120%) | ✅ pass |
| vtebench `scrolling_fullscreen` | ≥80% | 11 ms | 9 ms (122%) | 9 ms (122%) | 8 ms (138%) | ✅ pass |
| vtebench `scrolling` | ≥80% | 140 ms | 184 ms (**76%**) | 197 ms (**71%**) | 192 ms (**73%**) | ❌ miss in every mode, including headless |
| Idle CPU (30 s, idle shell) | ~0% | 0.00% | 0.00% | 0.00% (server + client) | — | ✅ pass |
| Typing latency (keystroke→screen) | within ~1 frame of Alacritty | p50 7.9 ms (0.17.0, n=200) | — (not measured) | p50 **11.1 ms** (n=200); Δp50 **+3.2 ms** | — | ✅ pass: Δp50 is under one frame (8.3 ms at 120 Hz); measured by `latency-probe`, 2026-12-06 |

¹ In socket mode, hyperfine's `--prepare` step starts the server and shell outside the timed region, while in-process mode times the shell spawn. That biases the result slightly (a few ms out of about 1.1 s) in socket mode's favour.

**Superseded first vtebench run.** In that run, vtebench started before any client was attached, so early samples ran headless at 80×24. That made socket `dense_cells` look like 13% and spread the scrolling family across 12–125%. Those numbers are **not evidence**. They're kept only in `spike/target/bench/vte-*.dat`.

## Where the cost is (§10 attribution)

**Renderer (CPU side only).** Cheap, apart from ligatures.
- Median `prepare` time: **134 µs** per frame in-process and **189 µs** over the socket, about **5 µs per changed row**.
- The p95 of about 2 ms is most likely the whole 16 MB glyph atlas being re-uploaded whenever a new glyph appears. Version 1 should upload only the changed sub-rectangles.
- GPU time and present weren't measured.
- Naive per-row shaping for ligatures (`--shape-rows`) costs about **990 µs per row**, roughly **28 ms per full-screen frame**. Version 1 must cache shaped runs and shape only runs that can form ligatures.

**Toolkit (egui).** Not implicated for throughput or idle.
- CPU use at idle is **0%**.
- The whole `App::ui` call has a median of **159–249 µs**. That figure *includes* our `prepare` and *excludes* egui tessellation, the egui-wgpu render pass and present. It is **not** a measure of egui's cost on its own.
- **Latency** (measured 2026-12-06, `latency-probe`): the spike's p50 is 11.1 ms against Alacritty's 7.9 ms, a Δp50 of +3.2 ms, within one frame (8.3 ms at 120 Hz). So the toolkit's frame pacing and present mode on Wayland don't break the latency target. See "Typing latency" below for the setup and caveats.

**Server-to-window link.** A small cost on scrolling, nothing measurable elsewhere.
- In the interleaved rounds, socket mode trails in-process by about 5 points on `scrolling` (71% vs 76%). It is level or ahead on `dense_cells` and `scrolling_fullscreen`.
- The median delay from server send to client apply is similar in both modes: 6.1 ms over the socket and 7.5 ms in-process. Both are dominated by waiting for the next display frame.

**Server terminal core.** This is where the `scrolling` miss is.
- Headless, with **no client and no updates**, scrolling reaches only **73%**.
- `scroll_bench` feeds vtebench's `y\n` payload straight into `TermCore`, with no threads and no PTY. It takes **130–166 ms per MiB**, which is about what the whole Alacritty app takes.
- **Hypothesis, not yet shown:** the gap is a mix of `alacritty_terminal` parsing cost under our configuration, the extra PTY→channel→core hop, and machine load. **No profiler was available** (`perf` isn't installed), so this is unconfirmed.

**The `select!` change** (the core reads the bounded PTY channel directly, removing the forwarding thread): **its effect is unmeasured.**
- Headless scrolling was 208 ms before and 203 ms after, in different sessions under different load.
- No same-session A/B comparison was run.

**A correctness bug found in review and fixed.**
- The core thread wrote input to the PTY *and* drained its output. A large paste into a raw-mode program that floods output (`stty raw; yes`) deadlocked the server permanently.
- Input now goes through a dedicated PTY writer thread. Test: `large_paste_into_flooding_program_does_not_deadlock`, which failed before the fix and passes after it.

**Rendering correctness**, checked against the spike client's own `--screenshot` output, so no other windows were captured:
- Correct: colors, bold, italic, inverse, background colors, CJK wide-character alignment, and color emoji.
- Correct: btop over the socket.
- Correct: killing the client and attaching a new one, with the shell kept alive.
- Known issue: vertical box-drawing lines show gaps. Version 1 should draw box and block characters procedurally.
- Known issue: glyphs wider than one cell that aren't flagged wide aren't clipped to their cell.
- Emoji need routing to a color emoji font. Version 1 makes this a setting and uses the Unicode emoji properties.

## Memory (measured) and proposed budgets

| | RSS |
|---|---|
| Server, idle shell, no client | **3.5 MB** |
| Server, idle shell, client attached | 5.8 MB |
| Server after `seq 1 200000` (10,000-line scrollback full at 103 columns) | 44 MB |
| Server after `cat` 100 MB | 71 MB (scrollback plus allocator high-water mark; not investigated) |
| Client, idle, one window | **92 MB** (wgpu/egui, fonts, 16 MB glyph atlas) |
| Spike in-process after `cat` / `seq` | 152 / 136 MB |
| Alacritty after `cat` / `seq` | 123 / 123 MB |

- **Scrollback is the dominant per-terminal cost.** `alacritty_terminal` stores 24 bytes per cell, so 10,000 lines × columns × 24 B comes to about **25 MB at 103 columns** and about **48 MB at 200 columns**.
- **Proposed budgets** (for the server-core and client plans to adopt or revise):
  - **Server:** ≤ 10 MB base, plus scrollback at 24 B per cell. Default scrollback should be chosen with this in mind: 10,000 lines × 200 columns ≈ 48 MB per terminal. Consider a lower default, or compressed scrollback.
  - **Client:** ≤ 100 MB for the first window. Start the atlas smaller and grow it on demand.

## Decision (§10 exit rules)

1. **Throughput and idle:** the toolkit is **not** the cause of any miss. Continue with **egui** for the chrome plus our own wgpu renderer.
   - Latency is now measured and the decision is **confirmed for latency** too: the spike is within one frame of Alacritty (ADR-0009, ADR-0013).
2. **The remaining miss is vtebench `scrolling`**, at 71–76%. It shows up **headless too**, so its main cause is the **server terminal core**, not the server-to-window link. The link adds about 5 points.
   - Per §10, keep the client/server architecture. The v1 server-core plan **must first profile** (`perf` on the server during socket scrolling, on a quiet machine) and only then optimize.
   - Likely areas, to be confirmed by profiling:
     - the PTY read path: buffer reuse, and fewer hops;
     - `alacritty_terminal` configuration and how often we take damage;
     - for the link, pull-based pacing and cell-level diffs.
3. **Hard requirement carried into v1:** PTY input is never written on the thread that drains PTY output (deadlock found in review).
4. **No §6 target is relaxed.** If `scrolling` still misses after profiling-guided optimization, it comes back to the owner.

## Still open

- **Typing latency: measured, PASS.** Typometer does not work on KDE Plasma Wayland (its injected keys never reached the X11 target window), so `tools/jetty-latency-probe` (ADR-0013; spec `2026-12-05-latency-probe-design.md`) replaced it. The gate run on 2026-12-06 (`REFRESH_HZ=120 scripts/perf-latency.sh`, KDE Plasma Wayland, eDP-1 2880x1800 at 120 Hz, scale 1.5, interleaved 4 blocks of 50 per target, all calibrations first try, 0 timeouts) gave:

  | Terminal (n=200) | min | p50 | p95 | max | mean | sd |
  |---|---|---|---|---|---|---|
  | Alacritty 0.17.0 | 2.8 | 7.9 | 11.8 | 12.5 | 8.0 | 2.6 |
  | Spike | 5.5 | 11.1 | 14.6 | 18.3 | 11.1 | 2.5 |

  All values are ms. Δp50 = **+3.2 ms**, under one frame (8.3 ms at 120 Hz), so the gate passes. **Scope:** the probe measures key injection to a composited frame received through the portal and PipeWire; it excludes display scan-out and pixel response, which are the same for every terminal. Absolute numbers are not end-to-end. An earlier single-terminal run (`run --target alacritty --samples 100`, 2026-12-05) gave p50 11.5 ms. The same day, two `compare` attempts failed calibration, which led to the calibration retry and clearer error. The internal `key_to_frame_us` remains only a partial proxy.
- **A quiet-machine rerun** of every benchmark with the `performance` governor (needs sudo), plus a same-session A/B of the `select!` change.
- **Profiling** of the server core on `scrolling`.
- **GUI interactive typing and drag-resizing** weren't exercised by the automated checks.
