# V0 Performance Spike — Results

Date: 2026-12-05 · Plan: `docs/superpowers/plans/2026-12-05-v0-performance-spike.md` · Spec §6, §10

## Conditions (read before trusting any number)

- **Machine:** Ryzen AI MAX+ PRO 395 (32 threads), KDE Plasma on Wayland, CachyOS. Window scale 1.5.
- **CPU governor:** `powersave`; platform profile `balanced` (couldn't be changed without sudo).
- **Load:** the machine was busy with unrelated work during every run (load average 9–26). Absolute times drifted by up to 2× between runs; for example, Alacritty's own vtebench scrolling result went from 110 ms to 201 ms.
- **Method:** the spike and Alacritty always ran in the same session, in the final round interleaved. **Relative numbers are meaningful; absolute ones are not.** A rerun on a quiet machine with the `performance` governor is still owed (see "Still open").
- **Reference terminal:** Alacritty 0.17.0, built locally with `cargo install` (default release profile, the same as the spike).
- **Grid size:** spike 103×28, Alacritty 100×30 (vtebench reruns forced Alacritty to 103×28).

## Results against the §6 targets

| Metric | Target | Alacritty | Spike in-process | Spike socket | Verdict |
|---|---|---|---|---|---|
| `cat` 100 MB, wall time (hyperfine, 5 runs) | ≥80% of Alacritty | 952 ms | 1126 ms (**85%**) | 1088 ms (**88%**) | ✅ pass |
| vtebench `scrolling` (interleaved rerun) | ≥80% | 201 ms | 247 ms (**82%**) | 293 ms (**69%**) | ⚠️ in-process passes; socket misses |
| vtebench `scrolling_fullscreen` | ≥80% | 13 ms | 11 ms (118%) | 11 ms (118%) | ✅ pass |
| vtebench `dense_cells` | ≥80% | 11 ms | 18 ms (**61%**) | 87 ms (**13%**) | ❌ miss, especially over the socket |
| vtebench, all 12 cases (first run, before the core fix) | ≥80% | — | 54–200% | 12–125% | ❌ the scrolling family and dense cells miss |
| Idle CPU (30 s, idle shell) | ~0% | 0.00% | 0.00% | 0.00% (server + client) | ✅ pass |
| Typing latency (keystroke→screen) | within ~1 frame of Alacritty | — | — | — | ⏳ **not measured**, needs the owner at the screen |
| Memory, RSS after `cat` 100 MB | budget to be proposed | 123 MB | 152 MB | 164 MB (server 71 + client 93) | see budgets below |
| Memory, RSS after `seq 1 200000` | budget to be proposed | 123 MB | 136 MB | 138 MB (server 44 + client 94) | see budgets below |

**Headless baselines** (no UI, no IPC):
- `parse_bench` (mixed text + SGR, 200×50): **122.6 MB/s**.
- `scroll_bench` (vtebench's `y\n` payload straight into `TermCore`, 103×28): **130–166 ms per MiB**. That's roughly the same as Alacritty's whole-app time, so most of the scrolling cost is `alacritty_terminal` itself, which both terminals share.

## Where the cost is (the attribution §10 asks for)

**Renderer:** cheap, apart from ligatures.
- Median `prepare` time: **134 µs** per frame in-process and **189 µs** over the socket, with p95 at about 2 ms. The p95 frames are the first ones, when glyphs are first rasterized into the atlas.
- That's about **5 µs per changed row**.
- Naive per-row shaping for ligatures (`--shape-rows`) costs about **990 µs per row**, roughly **28 ms per full-screen frame**. That fails any frame budget. Version 1 must cache shaped runs (keyed by row text and attributes) and shape only runs that can form ligatures.

**Toolkit (egui):** not a bottleneck.
- The whole `App::ui` call has a median of **159–249 µs** (p95 2.5–2.8 ms).
- CPU at idle is **0%**, because egui only redraws when something changes.
- **Verdict: egui is confirmed.**

**IPC hop (server→client link):** this is where the misses are.
- The median delay from server send to client apply is about the same over the socket as in-process: 6.1 ms against 7.5 ms. Both are dominated by waiting for the next display frame.
- Throughput tells a different story. On dense, rapidly changing output, socket mode loses a lot: `dense_cells` runs at 13% of Alacritty's speed over the socket, against 61% in-process.
- The cause: the core thread builds full-row updates every 4 ms, and the client process spends time decoding them. Every changed row is sent whole, including its colors and flags.

**Server PTY pipeline:** some overhead of its own.
- Headless, with no client attached, `scrolling` measured 208 ms before the fix and reached 93% of Alacritty after it.
- The fix was one cheap change: the core now reads the bounded PTY channel directly with `select!`, removing one thread hop.
- `dense_cells` headless was erratic (25%) under heavy load and needs a quiet-machine rerun.

**Rendering correctness**, checked against the spike client's own screenshots (`--screenshot`), so no other windows were captured:
- Correct: colors, bold, italic, inverse, background colors, CJK wide-character alignment, and color emoji.
- Correct: btop's truecolor box drawing and braille graphs, over the socket.
- Correct: closing the client and reconnecting a new one, with the shell kept alive.
- Known cosmetic issue: vertical box-drawing lines show gaps, because line height is 1.3× the font size. Version 1 should draw box and block characters procedurally, as Alacritty and WezTerm do.
- Emoji needed routing to a color emoji font, because the system monospace font (Adwaita Mono) ships monochrome emoji that win font fallback. Version 1 should make this a setting and use the Unicode emoji properties.

## Proposed memory budgets (spec §6 asked for them after the spike)

- **Client:** about 95 MB base for one window, mostly the wgpu/egui and font stack. Target ≤ 100 MB for one window, plus ≤ 10 MB for each extra visible terminal. The 2048² RGBA glyph atlas alone is 16 MB, so a smaller atlas that grows on demand is an easy win.
- **Server:** about 40 MB base. Target ≤ 50 MB base, plus ≤ 15 MB for each terminal at 10,000 lines of scrollback.
- **Comparison:** the spike in-process (136–152 MB) is close to Alacritty (123 MB). The split design costs roughly 40 MB extra for the second process. Accepted as the price of keeping sessions alive (ADR-0001).

## Decision (§10 exit rules)

1. **Toolkit is not the cause.** Continue with **egui** for the chrome and our own wgpu renderer. ADR-0002 moves from provisional to accepted (ADR-0009).
2. **IPC hop and server pipeline are the cause** of the vtebench misses. Per §10, optimize the transport and **keep the client/server architecture**. The v1 server-core plan must include:
   - **Pull-based pacing.** The client requests the next update when it's ready to draw a frame, instead of the server pushing on a 4 ms timer. No update is built that won't be drawn.
   - **Cell-level diffs against the last sent state,** instead of whole rows. Plus a compact encoding: run-length runs of identical attributes, and a palette index instead of RGB for indexed colors.
   - **Update building and serialization moved off the PTY-parse thread,** or a snapshot taken under a short lock as Alacritty does, so parsing never waits on encoding.
   - **No per-chunk allocation on the PTY path** (reuse buffers).
   - **vtebench runs as a performance gate** in that plan, on a quiet machine with the `performance` governor, against the §6 targets.
3. **No §6 target is relaxed.** If the socket mode still misses after those optimizations, it comes back to the owner (§10).

## Still open

- **Typing latency (Typometer, plus the internal `key_to_frame_us`)** needs the owner at the screen. Typometer must run under XWayland. Until then, the latency target is unverified.
- **A clean rerun** of all benchmarks with the `performance` governor (needs sudo) on an otherwise idle machine.
- **Interactive typing and drag-resizing** in the GUI weren't exercised by the automated checks. Input mapping and resize logic are unit-tested, and the PTY echo path is covered by server tests.
