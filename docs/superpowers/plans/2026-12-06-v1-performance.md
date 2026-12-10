# V1 Plan B — Performance Implementation Plan (the v1 performance wave)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Status:** written 2026-12-06; paused 2026-12-07 after Task 6 (owner: features first); **refreshed 2026-12-08** to run
as the v1 performance wave on today's `main`. Tasks 0–3 and 6 are done (§ Done). The rest is the wave, Tasks W0–W16.
The 2026-12-06 text of every task is in git (this file at `72f6b88`).

**Goal:** The v1 product passes every performance gate of the product spec §6, re-derived below for today's tree
(`jetty-vt`, the agent subsystem, git context, workspaces, the Overview and tray, polish A, shell integration, and what
polish B and the input plan land), led by profiles. ADR-0020's speed and memory switch condition, never measured
gate-grade, is measured and met. Every open `perf` issue is fixed or decided on evidence.

**Architecture:** No new crate and no wire change; one engine API addition (D4). W0 checks the base. W1 splits the two
dispatchers (#99, #50) before anything is measured. Tooling comes next: gate scripts that count the tray helper (W2),
a headless idle measurement with the real background services (W3), and an opt-in latency split trace (W4). Then
measurement: headless, engine and switch baselines (W5, agent) and owner Session 1 (W6). Fixes follow the evidence:
throughput and memory (W7), latency (W8). Then the #27 hygiene items: input without the terminal lock (W9), terminal
ops off the router (W10), push buffers (W11), the client reader (W12), the renderer (W13). The feature waves' cost
items follow (W14), then a rebase (W15) and one owner-present closing gate through `scripts/release-gate.sh` (W16).

**Tech Stack:** Rust 1.100 (edition 2024); `jetty-vt` (Jetty's own engine, ADR-0020) behind `jetty-term`; no product
crate depends on rio-vt or alacritty_terminal (both remain only in `tools/vt-diff`); crossbeam-channel 0.5,
parking_lot 0.12, postcard 1, eframe/egui/egui-wgpu 0.38 (eframe's default surface config is
`egui_wgpu::SurfaceConfig::LOW_LATENCY`: `AutoVsync`, frame latency 1, and Jetty's `native_options` does not override
it: read in the egui-wgpu and eframe 0.38.0 sources on 2026-12-08); criterion 0.8 (dev); `perf`; vtebench, hyperfine
and Alacritty from `spike/target/bench` in the primary clone (git-ignored); `tools/jetty-drainbench`,
`tools/jetty-latency-probe`, `tools/vt-diff` (`gate`, `bench`, `mem`, `fingerprint`, `benches/feed.rs`);
`scripts/bench-ab.sh`, `scripts/release-gate.sh`.

**Spec:** `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` §6 (the gates);
`git show 68540ac:docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md` §2 (anti-goals), §3.2 (memory), §7 (the switch gate).
Inputs: `docs/engineering/jetty-vt.md` § Measuring speed and memory (the engine gate and its fix rules; the retired
plan is `git show 7d29404:docs/superpowers/plans/2026-12-08-jetty-vt-07-performance.md`), the retired jetty-vt 08 plan's
Results (switch gate NOT MEASURED; `git show 9dabf65:docs/superpowers/plans/2026-12-08-jetty-vt-08-port.md`), and
`jetty-vt.md` § Over the wire (key events, positions, spans and search on the wire); ADR-0011, 0012, 0013, 0014, 0017, 0019
(agents), 0020, 0021 (Overview, tray), 0028 (git context); standards §1.4, §3, §6; the issues in § Issues.

## What changed since 2026-12-06

- **The engine.** The server ran `alacritty_terminal` 0.26 when Tasks 1–2 measured; then rio-vt (ADR-0018), now
  `jetty-vt` (ADR-0020, switched in `a5a465a`). `jetty-term` is a thin adapter: the OSC scan, `LineTracker` and the
  nine workarounds are gone. The switch landed with its speed and memory gate **NOT MEASURED** (jetty-vt 08 Results:
  `vt-diff gate` absent, machine busy); `vt-diff gate` landed afterwards (jetty-vt 07) and has no recorded run.
- **Input moved to the server (jetty-vt 09).** The client sends `Key`, `Text`, `Paste`, `FocusReport` and `Mouse`
  events; the router encodes each **under the terminal lock** (`router/input.rs` `encode_and_write`). In 2026-12-06's
  Task 7, input never locked. Selections, spans and search are position-based and read in chunks of 512 rows, the
  lock taken afresh per chunk (`query.rs` `run_chunked`), but still on the router thread.
- **New background work.** The router wakes every 500 ms while terminals live (`BUSY_POLL`: status and busy flags,
  one foreground ioctl per terminal). The git context host thread spawns `git` and watch-polls every 2 s. The agent
  host polls files every 250 ms while an agent is present. The config watch, hook listener and persist threads run
  too. The server starts a separate `jetty-tray` process (`apps/server/src/main.rs` `TrayLauncher`, on unless
  `JETTY_TRAY=0`).
- **The client grew:** menus, schemes, opacity, zoom, the Overview overlay, the activity panel, workspaces. Polish B
  (search bar, select mode, ligatures) and the input plan (IME, kitty switch) are in flight.
- **The rules changed (owner, 2026-12-07):** performance gates belong only to performance plans (standards §6). The
  windowed gates run through `scripts/release-gate.sh` (ADR-0017), and changes are judged with `scripts/bench-ab.sh`.

## Task map

| 2026-12-06 task | Status (2026-12-08) | Now |
|---|---|---|
| 0 Pre-flight | done | W0 re-checks today's base |
| 1 Headless profile and tools | done (`accf665`, `6110c70`; results `2058c4d`, `fccc12f`) | numbers stale; re-taken in W5 |
| 2 Criterion baselines | done (`80c1322`; results `480c412`) | numbers stale; re-taken in W5 |
| 3 Windowed tooling, `jetty` preset | done (`da3a1b2`, `ba3c4cb`, `696ba67`) | extended in W2 |
| 4 Owner Session 1 | not started | W6 |
| 5 Server-core gap | not started | W7 (throughput, memory), W8 (latency) |
| 6 Recently closed off the router | done (`9af1e11`, `12efd3e`) | none |
| 7 Router never takes a terminal lock | parked (`de07f59`, unlanded) | redone as W9 (input) and W10 (ops), D3 |
| 8 No allocation per push | not started | W11 |
| 9 Client reader blocks | not started | W12 |
| 10 Renderer | not started | W13 |
| 11 Rebase | not started | W15 |
| 12 Owner Session 2, ADR, landing | not started | W16 |
| — | new | W1 dispatcher split, W2–W4 tooling, W4b probe-anchored trace, W5 baselines, W14 feature-wave costs |

## Owner decisions — approved (2026-12-08)

The owner approved D1 to D14 of this refresh as recommended on 2026-12-08, including D4 (the jetty-vt `InputModes`
addition), D6 (the tray helper counts in idle CPU; its memory budget is set after Session 1), D7 (the scrollback budget
at 12 B per cell; W16 updates the product spec §6 server memory bound) and D8 (jetty-vt uses no more memory than rio-vt). W0 still checks
the facts each decision rests on; a fact that turns out false reopens its decision (stop and ask).

## Owner decisions — approved (2026-12-06), with today's status

The owner approved every recommendation of this plan on 2026-12-06. Those that still apply carry over to the wave's
tasks, decided to the recommendation; W0 verifies the facts each rests on, and a fact that turns out false reopens it
(stop and ask).

- **The `cat` waiver closes on the §6 bar alone (≥ 0.80 of Alacritty):** applies (W16).
- **ADR-0011: the thread changes go in a new ADR that supersedes it:** applies (W16). The ADR now has more threads
  to state (§ W16).
- **Stop and ask: a fix that needs a separate PTY read thread (R52):** applies (W7 stop rule).
- **Stop and ask: a change inside `alacritty_terminal`:** *superseded.* No product crate uses it (ADR-0020). A change
  inside `jetty-vt` is Jetty's own code. It is made under jetty-vt 07 Task 8's fix rules (W7 C4, M1). A change to a
  conformance expected value or to plan 01's pinned interfaces still stops; D4's `InputModes` is the one addition
  this plan asks for.
- **Stop and ask: a latency cause inside egui/wgpu's present path:** applies (W8). Configuring them through their
  public options is Jetty-owned and is not a stop.
- **Stop and ask: a memory excess inside alacritty's storage:** *superseded* by `jetty-vt` (W7 M1). A client excess
  outside Jetty-owned code (wgpu, the driver, egui) still stops (W6).
- **Later owner decisions that govern where they differ:**
  - 2026-12-07: features first, then this wave (standards §6, `3413de2`).
  - ADR-0017: the closing session runs `scripts/release-gate.sh`, which *supersedes* old Task 12 Step 2's three
    commands, and changes are judged with `scripts/bench-ab.sh`, which *supersedes* old Task 5's 2% rule (D5).
  - 2026-12-07: #99's two `too_many_lines` expects stay until a split after the feature waves, together with this wave.
  - 2026-12-08: the input plan keeps IME and the kitty switch; polish B builds its search bar on jetty-vt 09.

## Decisions for the owner (refresh, 2026-12-08)

Each is the plan's recommendation, then its cost, then a cheaper alternative where one exists. Until the owner rules,
a task that depends on one runs to the recommendation only up to its first code commit.

- **D1, base and start.** W1 and every measurement wait until polish B and the input plan have landed. They change the
  render pipeline, `jetty-term`, the router's input path and both dispatchers. W0 and the tooling tasks W2–W4 may
  start now. *Cost:* Session 1 waits for two feature plans. *Alternative:* start everything now and re-take W5/W6
  after rebasing over them (a second owner session).
- **D2, #99 and #50 go first (W1), before the baseline, and land on their own.** Why first:
  - The split is behavior-neutral and off the hot path, so measuring after it loses nothing, and W5/W6 measure the tree
    every later A/B starts from.
  - W9 and W10 rewrite the router's terminal plumbing. After the split they edit a short per-noun dispatcher, and their
    review shows performance diffs with no refactor noise.
  - Landing early stops the dispatchers growing again in other sessions.
  - #50's comment tied the router part to "after the performance plan's router changes", when Task 7 was about to
    land. With Task 7 redone (D3), W10 lands on the split code.

  *Cost:* W1 waits for D1's two plans (both add commands to the dispatchers), about one agent day before Session 1.
  *Alternative:* split last, after W16. That needs no wait, but W9/W10 edit the unsplit functions and the split
  rebases over every wave change.
- **D3, the parked Tasks 6 and 7.** Task 6 needs nothing: `062b47b` and `44e9085` landed as `9af1e11` and `12efd3e`
  (`git range-diff` shows them identical). Task 7 (`de07f59`) is **redone**, not cherry-picked. W10 builds it on
  today's router, with that commit's design and tests as reference.
  - The branch is 337 commits behind and touches 16 files.
  - The router has since gained `Key`, `Text`, `FocusReport`, `SelectRange`, `Span`, `Search`, `Reach::Shown`,
    previews, observers and chunked queries.
  - Its `TermOp` names a retired message (`SelectTextAbs`) and misses four live ones.
  - Its `AtomicBool` for bracketed paste becomes W9's published input modes.

  The owner deletes `plan/v1-perf-task7-parked` after W10 lands (`git branch -D`). *Cost:* about one agent day.
  *Alternative:* cherry-pick and resolve. Every server file conflicts, with the risk of silently dropping newer router
  behavior.
- **D4, input encoded from a published copy of the input modes (W9).** All PTY writes stay on the router.
  - `jetty-vt` gains `InputModes` (a `Copy` of the `Modes`, `KittyFlags` and `ScreenKind` its encoders read; their
    signatures show that is all they read).
  - The PTY reader publishes it after each parse, under the lock it already holds.
  - The router encodes from it, never taking the terminal lock.

  *Cost:* a public engine type outside plan 01's pinned contracts. A key sees the modes of the last completed parse,
  not of the parse in progress; the program's unread output races either way. *Alternatives:* (a) move all input to
  the session thread with W10's ops: no engine change, but each keystroke then waits behind that client's push and the
  terminal lock; (b) keep the lock: every keystroke waits for the reader's current parse and stalls every client
  meanwhile.
- **D5, accepting a change.** Keep a candidate when both hold:
  - (a) `scripts/bench-ab.sh`, after a clean A/A, reads "faster" on its target case, *or* criterion's comparison
    against the saved `wave-base` baseline reports an improvement on the hot-path bench it targets (the `change:`
    interval wholly below 0);
  - (b) `bench-ab.sh` reads "slower" on no case.

  This replaces the 2026-12-06 rule (a median ≥ 2% better with disjoint ranges), which standards §6 superseded.
  *Cost:* gains under 10% end to end are accepted on micro-bench evidence. *Alternative:* standards §6 verbatim, "faster"
  by `bench-ab.sh` only, which rejects every gain under 10% end to end.
- **D6, the tray helper.** The idle CPU gate sums server, client and `jetty-tray`. Tray RSS is an INFO line in
  Session 1, and the owner sets its budget from that number (recommended: measured × 1.5, rounded up to the next
  1,000,000 B). Throughput and latency runs set `JETTY_TRAY=0`: the tray is on neither path, and a notification could
  change the probe's screen region. *Cost:* script changes and a harder idle gate. *Alternative:* `JETTY_TRAY=0`
  everywhere, with the tray measured only as INFO.
- **D7, the server scrollback budget re-derived for `jetty-vt`:** 10,000,000 + 10,000 × cols × **12** B (22,360,000 at
  103 columns), in place of × 24 B (alacritty's cell). W16 applies it only if Session 1 measures ≥ 10% margin under
  it, and amends the product spec §6 server memory bound with the owner's text. *Cost:* a spec change, and a gate that can fail on allocator high
  water. *Alternative:* keep × 24 B (34,720,000). `jetty-vt` (8-byte-class cells; about 9.2 B per cell measured
  informally, § D8) leaves most of that unused, so the gate would catch no ordinary regression.
- **D8, `jetty-vt` memory against rio-vt (the engine gate's memory leg).** Informally measured on 2026-12-08 (three
  `vt-diff mem` runs each, release build, load average 7–8, **not gate-grade**): engine growth `jetty-vt` 9,240 /
  9,236 / 9,044 KiB, rio 9,012 / 9,140 / 9,140 KiB, alacritty 24,952 / 25,020 / 25,020 KiB. On medians (9,236 against
  9,140) the leg would read FAIL by about 1%. W7 M1 makes a measured `jetty-vt` storage fix to reach ≤ rio; the gap
  is about 10 B per row over 10,028 rows. If three iterations do not reach it, the owner decides a tolerance.
  *Cost:* engine work for a 1% gap. *Alternative:* the owner amends design §7's memory leg now to "≤ rio + 2%".
- **D9, the engine gate and the switch A/B are this wave's gates too.** `vt-diff gate` must read PASS in W5 (or after
  W7's fixes) and again in W15. `scripts/bench-ab.sh 8530aaa` (rio-vt Jetty to the wave's HEAD) must show no
  "slower" row, or each one is explained in the ledger. ADR-0020 decision 5 made both the switch condition, and the
  switch landed with neither measured. *Cost:* a quiet-machine run of about 10 minutes (agent) per checkpoint.
  *Alternative:* record them without gating.
- **D10, Session 1 runs `release-gate.sh`, with no spike column:** the `cat` waiver closes on §6 alone, and #4 retires
  the spike as a target. *Cost:* no spike comparison. *Alternative:* also `SPIKE=1 scripts/bench-slice.sh` (about 10
  more minutes).
- **D11, the latency split trace (W4) comes before Session 1.** #3 measured Jetty about 20 ms over Alacritty, under
  load. With the trace, the first owner session already says which stage holds the gap. *Cost:* one opt-in task
  across server and client (one relaxed atomic load per event when off). *Alternative:* build it only if Session 1
  fails latency, which costs another owner session.
- **D12, headless idle with the real context and agent hosts (W3).** Agents can then A/B an idle fix without the
  owner. *Cost:* `jetty-drainbench` repeats about 30 lines of `apps/server`'s composition and gains the
  `jetty-context` and `jetty-agents` dependencies. *Alternative:* per-thread INFO lines in `bench-idle-mem.sh`
  only, which needs the owner present for every idle measurement.
- **D13, the feature waves' cost items are evidence-led (W14).** That includes the per-frame allocations they
  reported (#97, #106, #131). Each is fixed when W14's fixed threshold is crossed; otherwise its number goes on the
  issue. *Cost:* reported breaks of standards §1.4 may stay until they show in a profile. *Alternative:* fix every
  reported per-frame allocation now (about a dozen small caches), unmeasured.
- **D14, #80 (governor and lock checked before the build) and #7's first item (count evicted probe frames) go into
  W2.** The rest of #7 and #78 stay open. *Cost:* small. *Alternative:* leave both issues open.

## Issues

| Issue | Disposition |
|---|---|
| #5 Plan B | this plan; closes after W16 |
| #27 Plan A follow-ups | persistence done (Task 6); router lock W9/W10; push allocation W11; client poll W12; renderer W13; benches done (Task 2); `cat` and `scrolling` W6/W7 |
| #3 latency | W4, W6, W8; closes after W16 if the gate passes |
| #4 quiet-machine reruns | conditions enforced by `preflight` and `release-gate.sh`; the spike is no longer a target; closes after W16 |
| #51 drainbench rerun | W5 (`bench-headless.sh` and `bench-ab.sh` on a quiet machine); closes after W5 is recorded |
| #89 polish A costs (font fallback scans) | W14 |
| #97 git context costs | W3 (idle), W5, W6, W14 |
| #106 agent subsystem costs | W3, W6 (`IDLE_AGENT=1`), W14 |
| #131 Overview, tray, notification costs | W2 (tray), W6, W14 |
| #7 probe capture follow-ups | first item in W2 (D14); the rest stays open |
| #80 release-gate governor before build | W2 (D14) |
| #99, #50 (router part) | W1 (D2) |
| out of scope | #78 (script test gaps), #94 (context host drop, a bug), #81 (Select All in parts) |

## Global Constraints

### Gates, re-derived for today's tree

All apply before this plan lands. "Changed" names what differs from 2026-12-06 and why.

| Gate | Threshold | Measured by | Changed |
|---|---|---|---|
| vtebench, every case | `time(Alacritty)/time(jetty) ≥ 0.80` per case | `bench-slice.sh` in `release-gate.sh` | threshold same; W0 counts the cases (12 at writing); every old ratio is stale (engine changed twice) |
| `cat` 100 MB | ≥ 0.80 of Alacritty | same | same; old 0.88 stale |
| Idle CPU, 30 s | ≤ 0.20% for server + client + **tray** | `bench-idle-mem.sh` | the tray helper is a Jetty process the server starts (D6). The terminal's folder is a git repository, so the context host's 2 s watch poll runs, as in daily use. The router's 500 ms poll runs while any terminal lives. The agent host polls only with an agent (INFO, `IDLE_AGENT=1`). |
| Latency | Δp50 ≤ one frame (8.33 ms at 120 Hz) | `perf-latency.sh` (`LATENCY_TARGET=jetty`) in `release-gate.sh` | keys now pass through the server's encoder and, until W9, its terminal lock; the preset sets `JETTY_TRAY=0` (D6) and the W4 trace |
| Client RSS | < 100,000,000 B, one window, idle shell | `bench-idle-mem.sh` | threshold same. ADR-0014's 96,816 KiB (a 0.9 MB margin) predates polish A, the Overview, the activity panel and the menus. The margin is unknown: the highest memory risk. |
| Server RSS, idle | < 10,000,000 B | same | same; more threads and state (context, agents, hook listener, config watch, persist) |
| Server RSS, full scrollback | < 10,000,000 + 10,000 × cols × 24 B (34,720,000 at 103) until W16; × 12 B after if D7 holds | same | 24 B was alacritty's cell; `jetty-vt`'s are 8-byte class (D7) |
| Tray RSS | INFO in Session 1; budget set by the owner (D6) | `bench-idle-mem.sh` | new process |
| Engine speed and memory | `vt-diff gate` reads PASS | `target/release/vt-diff gate` (agent, quiet machine) | new (D9): ADR-0020's switch condition |
| Switch, end to end | no "slower" row, or each explained | `scripts/bench-ab.sh 8530aaa` | new (D9) |
| Hot-path benches | a regression over 10% needs a written justification (standards §3) | `cargo bench` | adds `vt-diff` `feed/*` and `select/search_10k_x_200` (W3) |

**How the gates are read** (kept from 2026-12-06):
- A time ratio is `time(Alacritty)/time(jetty)`. For a case whose Alacritty median is under 20 ms the means of all
  samples are used, otherwise medians (`bench-slice.sh` implements it).
- "About 0%" idle is ≤ 0.20%. Memory gates are in bytes of RSS.
- Two windows, Alacritty idle and an idle agent are INFO only. Each window is its own client process (ADR-0014), so
  per-client idle costs add up per window.

**The engine gate and the slice gates.**
- `vt-diff gate` measures the engine alone, in process: rio-vt (A) against `jetty-vt` (B) on the five Plan B payloads
  (`scrolling`, `scrolling_fullscreen`, `dense_cells`, `text`, `unicode`). It applies `bench-ab.sh`'s rule after an
  A/A, and adds RSS growth for 200,000 lines at 103x28 with 10,000 lines of scrollback. Its baseline is rio-vt, not
  Alacritty, and it sees no PTY, thread, server or client.
- The slice gates measure the product end to end against Alacritty.
- The engine gate is the switch condition (ADR-0020) and the first diagnostic: a slice FAIL whose headless profile
  (W5) puts the time in `jetty_vt` goes to W7 C4, which uses 07's tools. A FAIL elsewhere (reader loop, kernel time,
  session, client) is not visible to it.
- Passing the engine gate does not imply the slice gates, and failing it does not by itself fail them (rio-vt may be
  slower than Alacritty).
- Memory: the engine leg compares growth with rio; the server scrollback gate bounds the whole server process.

**What is stale in the 2026-12-06 numbers** (§ Results keeps a summary for comparison only):
- Every headless median, per-thread figure, flat profile and symbol class. They were measured on alacritty_terminal
  0.26 at `ac14aa3`. Class P (alacritty parse) and W (the OSC scan, `LineTracker`) no longer exist.
- The criterion baselines. The ids `parse/*/bare` now measure `jetty-vt`. `term_state` wraps a different adapter.
  `select/text_between_10k_x_200` now reads in 512-row chunks. `select/text_between_abs_10k_x_200` is gone.
  `update/*` and `apply/*` carry positions. Each id needs a new baseline.
- The 9.2 ms "Select All lock hold" and Task 7 Step 5's no-chunking decision: moot, queries are chunked.
- Plan A's ratios (`scrolling` 0.71, `cat` 0.88), ADR-0014's client RSS, and #3's +20 ms (measured under load with the
  client encoding keys).
- `PROTO_VERSION 5` (it is 10 at writing).
- Likely still true, to re-check in W5: the reader loop (`jetty-pty/src/feed.rs`, R52) is unchanged in shape. The
  kernel-dominated `scrolling` profile (74% kernel, 1.29 M voluntary switches in 10 s: one wake per tiny vtebench
  write) may persist.

**Measurement conditions** (folds in #4):
- A quiet machine: the `performance` governor and a 1-minute load average under 1.0, before and after; the screen
  unlocked.
- Interleaved runs: ≥ 3 rounds windowed, ≥ 5 headless.
- Never change the governor, stop other work, or set `ALLOW_NOISY=1` to get a verdict. Not quiet is NOT MEASURED, and
  NOT MEASURED is not a verdict.

### Architecture and code

- Standards in full, especially §1.4: no locks held across I/O, no per-cell or per-frame allocation on hot paths,
  PTY input written only by the writer thread. TDD, `scripts/check.sh` before every commit (name the counts),
  Conventional Commits scoped by crate.
- ADR-0011 stands until W16: one reader/parser thread per terminal parses each read under the terminal lock, and
  there is no async runtime. **A separate PTY read thread is never adopted by this plan** (W7 stop rule).
- **No wire change.** `PROTO_VERSION` stays as W0 records it, and `crates/jetty-protocol/tests/golden.rs` is not
  edited. A task that seems to need a wire change stops and asks.
- **Engine changes** (`crates/jetty-vt`) follow jetty-vt 07 Task 8's rules:
  - before and after numbers: a criterion baseline comparison on `feed/<payload>/jetty-vt`;
  - unchanged `vt-diff fingerprint jetty-vt` output;
  - the ratchets: `cargo test -p vt-diff --test conformance failures_match_known_failures`, and
    `cargo run -p vt-diff -- uncovered` matching `tools/vt-diff/corpus/uncovered.txt`;
  - the owning module's tests unchanged; no `unsafe`, no new dependency, no change to an expected value.

  D4's `InputModes` is the only API addition.
- Agents never start a windowed script: `bench-slice.sh`, `bench-idle-mem.sh`, `perf-latency.sh`,
  `profile-windowed.sh` and `release-gate.sh` open windows on the owner's desktop. Headless tools
  (`jetty-drainbench`, `bench-headless.sh`, `bench-ab.sh`, `profile-headless.sh`, `vt-diff`, `cargo bench`) are agent
  work.
- Stage by path; never `git add -A`, never a bare `git stash`, never write git config; revert a rejected candidate with
  `git restore <paths>`.

### Profiling

`kernel.perf_event_paranoid` is 2 on this machine (checked 2026-12-06; W0 re-checks). Flat profiles
(`perf record -F 2999 -m 16 -p <pid>`, `perf report --stdio --sort comm,dso,sym`) and `perf stat -e
cycles:u,instructions:u --per-thread` work at 2. Call graphs need the owner: `sudo sysctl -w
kernel.perf_event_paranoid=1`, then afterwards `sudo sysctl -w kernel.perf_event_paranoid=2`;
`cat /proc/sys/kernel/perf_event_paranoid` must print `2`. At paranoid 2 kernel time per thread is schedstat CPU minus
`cycles:u`-derived user time (the 2026-12-06 method).

### Owner-present sessions

Each needs the owner at the machine, the screen unlocked, other work stopped (other sessions' builds included), and
hands off the keyboard and mouse. Before the first latency run of a session, approve the screen-share dialog with one
`LATENCY_TARGET=jetty REFRESH_HZ=<Hz> scripts/perf-latency.sh` run (the choice is saved).
1. **Session 1 (W6), about 40 minutes:** `release-gate.sh` (about 25 minutes), windowed profiles, the latency split.
   Optional: an idle `claude` (`IDLE_AGENT=1`) and the `sysctl` for call graphs.
2. **Session 1b (W8, only if it has latency candidates), about 5 minutes per candidate build:** `perf-latency.sh`.
3. **Session 2 (W16), about 30 minutes:** `release-gate.sh` on the final code.

Plus one Session 2 per failed closing gate. Decision checkpoints (D1–D14, the W7 stop rule) are messages to the owner,
not sessions.

### Base and parallel execution

- Worktree `~/Solutions/jetty-v1-perf-refresh`, branch `plan/v1-perf-refresh` (or a fresh `scripts/new-worktree.sh`
  worktree for the wave; never `~/Solutions/jetty/.worktrees/v1-performance`, the paused branch's).
- Never base work on another session's unlanded branch.
- D1: W2–W4 may run now. Before W1, rebase onto a `main` that contains polish B and the input plan, rebuild, and re-run
  `scripts/check.sh` (name the counts).
- Overlaps found at writing (`git diff --name-only main...<branch>`):
  - `plan/v1-polish-b`: `jetty-protocol`, `jetty-term`; later ligatures in `jetty-render`.
  - `plan/v1-input`: `jetty-server`, `jetty-term`, `jetty-pty`, `jetty-ui`, `jetty-protocol`, `apps/server`,
    `tools/jetty-drainbench`.
  - `plan/tray-respawn`: `apps/server`, `apps/tray`, `jetty-server`.
  W0 repeats the scan.
- Whichever lands second rebases and carries the other's changes through moved code. In particular, a router terminal
  command another plan adds goes to W10's session ops or to W9's input path.
- Landing: in pieces at the owner's direction (W1 alone, D2; W2–W4 tooling), the rest after W16. `scripts/land.sh`
  only when the owner asks.

### Files each task touches (C create, M modify)

| Task | Files |
|---|---|
| W0 | M this plan (Rulings) |
| W1 | M `crates/jetty-server/src/router/commands.rs`, M `crates/jetty-server/src/router.rs`, M `crates/jetty-server/src/router/launch.rs`, C `crates/jetty-server/src/router/layout.rs`, M the router modules that receive arms (`windows.rs`, `workspaces.rs`, `overview_actions.rs`, `observers.rs`); M `crates/jetty-ui/src/app/commands.rs`, M `crates/jetty-ui/src/app.rs`, M the `app/` modules that receive arms; at most one new module per crate |
| W2 | M `scripts/bench-common.sh`, `scripts/bench-idle-mem.sh`, `scripts/release-gate.sh`, `scripts/tests/release-gate.test.sh`; M `tools/jetty-latency-probe/src/target.rs`, its capture module(s) and summary printer |
| W3 | M `tools/jetty-drainbench/src/main.rs`, `tools/jetty-drainbench/Cargo.toml`, `Cargo.lock`; M `crates/jetty-term/benches/pipeline.rs` |
| W4 | C `crates/jetty-server/src/latency.rs`, M `crates/jetty-server/src/{lib.rs, router/input.rs, session.rs}`; C `crates/jetty-ui/src/latency.rs`, M `crates/jetty-ui/src/{conn.rs, app.rs, lib.rs}`; M `crates/jetty-platform` (monotonic clock helper; `Cargo.toml` features); M `apps/server/src/main.rs`, `apps/client/src/main.rs`; M `tools/jetty-latency-probe/src/target.rs`; C `scripts/latency-split.sh`, C `scripts/tests/latency-split.test.sh` |
| W4b | M `tools/jetty-latency-probe/src/{probe.rs, measure.rs, target.rs}` (as the sample path selects); M `crates/jetty-ui/src/{latency.rs, app.rs, app/session.rs}` and the module that installs the paint callback; M `crates/jetty-render/src/pipeline.rs` (paint stamp); M `scripts/latency-split.sh`, `scripts/tests/latency-split.test.sh`, `scripts/perf-latency.sh` |
| W5, W6 | M this plan |
| W7 | M `Cargo.toml` (`[profile.release]`, C1); only as the profile selects: `crates/jetty-pty/src/feed.rs`, `crates/jetty-term/src/term.rs`, `crates/jetty-server/src/damage.rs`, `crates/jetty-vt/src/**`; M `docs/engineering/jetty-vt.md` if a described structure changes; M this plan |
| W8 | only as the split selects: `crates/jetty-server/src/session.rs`, `crates/jetty-ui/src/{app.rs, conn.rs}`; M this plan |
| W9 | M `crates/jetty-vt/src/{terminal.rs, input/mod.rs, lib.rs}`, M `crates/jetty-term/src/{input.rs, lib.rs}`, M `crates/jetty-pty/src/{feed.rs, io.rs, spawn.rs}`, M `crates/jetty-pty/tests/pty.rs`, M `crates/jetty-server/src/router/{input.rs, rerun.rs}`, M `crates/jetty-server/tests/{input.rs, isolation.rs, common/mod.rs}`, M `docs/engineering/jetty-vt.md` |
| W10 | M `crates/jetty-server/src/{router.rs, router/commands.rs, router/queries.rs, client.rs, session.rs, query.rs}`, C `crates/jetty-server/src/session/ops.rs`, M `crates/jetty-server/tests/{session.rs, queries.rs, windows.rs, security.rs, common/mod.rs}`; `tests/isolation.rs` only for a comment |
| W11 | M `crates/jetty-protocol/src/{framing.rs, row.rs, lib.rs}`, M `crates/jetty-term/src/encode.rs`, M `crates/jetty-term/src/tests/*` (the encode tests), M `crates/jetty-server/src/session.rs`, M `crates/jetty-term/benches/pipeline.rs` |
| W12 | M `crates/jetty-ui/src/conn.rs` |
| W13 | M `crates/jetty-render/src/pipeline.rs`, `crates/jetty-render/tests/gpu_smoke.rs`, `crates/jetty-render/benches/prepare.rs`; only if the slot rule fires: `grid.rs`, `shader.wgsl`, `atlas.rs`, `boxdraw.rs` (and the ligature module polish B adds) |
| W14 | as each item's evidence selects (§ W14 table); M this plan |
| W15 | none (rebase) |
| W16 | M this plan (waiver closing, § Results); comment on #27; C `docs/adr/NNNN-server-threading.md` (next free number at merge); M `docs/adr/0011-…` (status line); M `docs/adr/0002-…`, `0009-…` (status lines, if latency passes); M `docs/engineering/standards.md` §3 (bench list); if D7 holds: M `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` §6, `scripts/bench-idle-mem.sh`, `scripts/release-gate.sh`, `scripts/tests/release-gate.test.sh` |

## Review Focus

1. **The windowed scripts must never reach the owner's daily Jetty.** Task 3's private XDG environment keeps the
   server and client apart (`jetty_env_is_private_and_wayland_absolute`). The tray helper is the new path out: it
   talks to the owner's session bus. W2 Step 1 checks it cannot take over or disturb the daily tray, and falls back to
   `JETTY_TRAY=0` if it can.
2. **A key typed while the reader parses a flood** reaches the program without waiting for the terminal lock and
   without stalling other clients. Bytes still arrive in the order typed, with no interleaving with paste or mouse
   bytes, because every PTY write stays on the router → W9 `typing_does_not_wait_for_the_terminal_lock`,
   `input_modes_never_take_the_terminal_lock`.
3. **Modes change between a key and its encoding** (a program turns on application cursor keys, then reads a key). The
   published copy is updated after every parse and every synchronized-update flush, so a key sent after the parse
   that set the mode sees it → W9 `input_modes_follow_the_program`.
4. **A terminal command for a background tab, a hidden scratch terminal, or a terminal that exits while the command is
   queued** applies or is harmless; never a panic or a hang → W10 `resize_of_a_background_terminal_applies`,
   `command_after_terminal_exit_is_harmless`.
5. **Copy answers stay in request order** across the session's ops and the router's own answers (the client pairs
   `SelectedText` with its copies) → W10 `answers_keep_request_order`.
6. **Select All or a search over a full scrollback while the program floods output** completes. Other clients'
   commands do not wait, and output keeps flowing → W10 `select_all_under_flood_completes`.
7. **A panic in a terminal op on a session thread** ends that terminal, not the session or the server. Every client
   gets the notice and every request gets exactly one answer → `tests/isolation.rs`, kept passing by W10.
8. **A client floods terminal ops at a locked terminal:** its queue stays within the budgets, and it is dropped like a
   client that stops reading → W10 `terminal_ops_count_against_the_queue_budget`.
9. **One huge message does not pin a session's frame buffer at that size** → W11
   `frame_buffer_shrinks_after_a_large_message`.
10. **The latency trace costs nothing when off and never reaches a log unasked** → W4 `trace_off_records_nothing`.

---

## Done (2026-12-06 to 2026-12-07)

- **Task 0, pre-flight:** base `ac14aa3` held the fixes and shell-integration plans; rulings in § Rulings ledger.
- **Task 1, headless profile:** `accf665` (`jetty-drainbench` `--runs/--grid/--hz/--scrollback/--thread-stats/--cmd`,
  `bench-headless.sh`, `profile-headless.sh`, `require`), `6110c70` (thread stats without polling, sample ranges);
  results `2058c4d`, `fccc12f`.
- **Task 2, criterion benches:** `80c1322` (`jetty-term` `pipeline`, `jetty-ui` `grid_apply`, `jetty-render`
  `prepare`); results `480c412`. Since then jetty-vt 08 `96aed27` moved the bare arm to `jetty-vt`, and 09 reworked
  `select`.
- **Task 3, windowed tooling:** `da3a1b2` (the `jetty` latency preset in a private environment), `ba3c4cb` (hidden
  `--maximized`), `696ba67` (preflight/postflight, all vtebench cases, memory budget, two-window INFO,
  `profile-windowed.sh`).
- **Task 6, Recently closed off the router:** `9af1e11`, `12efd3e` (the `jetty-persist` thread; the router joins it on
  exit).

---

## The wave

### Task W0: Pre-flight

**Files:** this plan, "Rulings ledger" (only for a mismatch). No commit otherwise.

- [ ] **Step 1: Base (D1).** `git log --oneline main` shows polish B's and the input plan's landings; if not, only W2–W4
  may proceed. `git worktree list`; for each `plan/*` branch ahead of `main`, compare `git diff --name-only
  main...<branch>` with § Files and record the overlaps.
- [ ] **Step 2:** Record `grep -n "PROTO_VERSION: u32" crates/jetty-protocol/src/lib.rs`, and
  `cat /proc/sys/kernel/perf_event_paranoid`.
- [ ] **Step 3: Re-verify the facts the tasks rest on.** Each is a command and the expected finding at writing:
  - `grep -n "state().lock()" crates/jetty-server/src/router/{input,rerun,commands,queries}.rs` names the input
    encoder, bracketed paste, Scroll/ScrollToBottom and the query locks.
  - `grep -n "fn resize" -A12 crates/jetty-pty/src/io.rs` takes the state lock, then the master.
  - `crates/jetty-vt/src/terminal.rs` `encode_*` delegate to `input::encode_*(&Modes, KittyFlags[, ScreenKind])`, and
    `Modes`, `KittyFlags` and `ScreenKind` are `Copy`.
  - `crates/jetty-ui/src/conn.rs` has `POLL` and `Transport::recv_timeout`.
  - `crates/jetty-render/src/pipeline.rs` puts `viewport_px` in `full` and writes one `write_buffer` per row;
    `SLOTS_PER_CELL` is 7.
  - `crates/jetty-protocol/src/framing.rs` `write_msg` builds a new `Vec`.
  - `crates/jetty-pty/src/feed.rs` `Feeder::route` builds a `Vec` per batch with events; `TermState::feed` calls
    `Instant::now()` per call.
  - `apps/server/src/main.rs` starts `jetty-tray` (`TrayLauncher`, `JETTY_TRAY`).
  - `tools/jetty-drainbench/src/main.rs` uses `NoContext`, `NoAgents` and `helper: None`.
  - `crates/jetty-server/src/router/commands.rs` and `crates/jetty-ui/src/app/commands.rs` carry the two
    `#[expect(clippy::too_many_lines)]`.
  A mismatch that changes a task's interface: record a ruling and adapt the task. One that removes a task's reason
  (another plan already fixed it): mark the task "not needed" with the evidence. One that reopens a decision: stop and
  ask.
- [ ] **Step 4: Bench prerequisites.** Run `(BENCH_HEADLESS=1; source scripts/bench-common.sh; require "$VTE_BIN"
  "$DATA" "$ALACRITTY" "$HYPERFINE"; ls "$VTE_BENCHMARKS" | wc -l; "$ALACRITTY" --version)`. Record the case count
  and the Alacritty version. Missing files are the owner's to rebuild in the primary clone.
- [ ] **Step 5: Issues.** `gh issue list --label perf --state open`: any perf issue missing from § Issues is added to
  W14 or given a ruling.
- [ ] **Step 6: The parked branch.** `git range-diff fccc12f..44e9085 9af1e11~1..12efd3e` shows both Task 6 commits as
  equal, so only `de07f59` remains. Read `git show de07f59` before W10.

---

### Task W1: Split the dispatchers by noun (#99, #50's router part)

Behavior-neutral (D2). `Router::command` (about 130 lines) and `ClientApp::run` (about 120 lines) carry provisional
`too_many_lines` expects. `router.rs` (955 lines at writing) still holds `spawn`, `base_spec` and `spawn_with`.

**Files:** see § Files.

**Interfaces:**
- No public API, wire or behavior change.
- `Router::command` dispatches by noun, each arm one call: layout (tabs, panes, scratch, focus, ratios) into the new
  `router/layout.rs`, then windows, workspaces, Overview, launch and reopen, and terminal commands into their existing
  modules.
- `spawn`, `base_spec` and `spawn_with` move to `router/launch.rs`.
- `ClientApp::run` dispatches by noun into the `app/` modules that already own each noun.
- Two #99 folds:
  - `ClientApp::new`'s tuple-let becomes named lets.
  - The side-effecting `if self.new_terminal(&cmd)` match guard becomes an explicit branch before the match.
- Each touched module stays under about 400 lines.

- [ ] **Step 1: The failing check.** Delete both `#[expect(clippy::too_many_lines)]` attributes. Run `cargo clippy
  --workspace --all-targets -- -D warnings`: it FAILS with `too_many_lines` on `Router::command` and
  `ClientApp::run`. Record `cargo test --workspace` counts before any move.
- [ ] **Step 2: Split** per Interfaces, one crate at a time.
- [ ] **Step 3:** `scripts/check.sh` green. Test counts equal Step 1's (name them); no test changed except `use` lines.
  `wc -l crates/jetty-server/src/router.rs crates/jetty-server/src/router/*.rs crates/jetty-ui/src/app.rs
  crates/jetty-ui/src/app/*.rs` recorded.
- [ ] **Step 4: Commit** `refactor(jetty-server): Router::command dispatches by noun; spawn moves to router/launch.rs`
  and `refactor(jetty-ui): ClientApp::run dispatches by noun`. No bench: no hot-path code changed (the router's
  dispatch is not on the PTY or render path). The owner may land W1 alone (D2) and closes #99 and #50 with the sha.

---

### Task W2: Gate scripts for today's processes (D6, D14)

**Files:** see § Files.

**Interfaces:**
- `bench-common.sh` `jetty_server_start` passes `JETTY_TRAY="${BENCH_TRAY:-0}"`.
- `bench-idle-mem.sh`:
  - The one-window idle run uses `BENCH_TRAY=1` and gates `idle CPU over 30 s, server + client + tray`.
  - New `INFO` lines: tray RSS; per-thread CPU ms and voluntary switches over the 30 s for each measured process (top
    10 by CPU, from `/proc/<pid>/task/*/{comm,schedstat,status}`); and `bytes per cell` = (scrollback RSS − idle
    server RSS) / (10,000 × `COLS`).
  - `IDLE_AGENT=1` (owner-present, off by default) adds an INFO run with `claude` idle in the terminal.
- `release-gate.sh` checks the governor and the screen lock after its refusals, before building (#80). The idle
  threshold text names the tray.
- `jetty_latency_probe::target::jetty_env` adds `("JETTY_TRAY", "0")`.
- The probe counts frames evicted from its drop-oldest queue and prints `evicted frames: N` per target in the summary
  (#7, first item).

- [ ] **Step 1: Tray safety, before any code.** Read `crates/jetty-tray/src` and `crates/jetty-dbus/src` for a
  well-known bus name request, a replace flag, or a notification sent at start. A bench tray runs with a private
  `XDG_RUNTIME_DIR` on the owner's session bus. If it could take over or disturb the owner's daily tray, keep
  `BENCH_TRAY=0` in `bench-idle-mem.sh` too, record the tray as NOT MEASURED in the gate and write a ruling (D6's
  fallback).
- [ ] **Step 2: The failing tests.**
  - `target.rs` `jetty_env_disables_the_tray_helper`; the state is `jetty_env_is_private_and_wayland_absolute`'s.
  - In the capture module's tests (find them with `grep -rn "#\[test\]" tools/jetty-latency-probe/src/capture*`),
    `evicted_frames_are_counted`: six frames into the four-slot queue with no consumer → 2 evictions.
  - `scripts/tests/release-gate.test.sh` `governor_checked_before_build`: a stub governor file reading `powersave`
    and a build stub that records it ran → exit 2, and the build stub never ran. Follow the file's existing stub
    pattern.
- [ ] **Step 3:** `cargo test -p jetty-latency-probe --lib` and `bash scripts/tests/release-gate.test.sh` — FAIL.
- [ ] **Step 4: Implement** per Interfaces.
  - The scrollback run's budget is unchanged until W16 (D7).
  - The shell's folder must be a git repository, so the context host's watch poll runs. Find out where the server
    starts a terminal (the client's folder or the server's), and start it from `$ROOT` accordingly.
  - Run `shellcheck` on every changed script if installed.
- [ ] **Step 5:** the Step 3 commands — PASS (name the counts).
- [ ] **Step 6: Commit** `chore(scripts): the idle gate counts the tray helper; per-thread idle lines; the release gate
  checks the governor before building` and `feat(jetty-latency-probe): count evicted frames; the jetty preset runs
  without the tray helper`.

---

### Task W3: Headless idle with the real services, and the missing search bench (D12)

**Files:** see § Files.

**Interfaces:**
- `jetty-drainbench --idle SECS [--terminals N] [--services] [--cwd DIR]`:
  - It runs the in-process server and headless client, opens `N` terminals (tabs, default 1) running `--cmd`
    (default `sleep infinity`) in `DIR` (default: the current folder), waits 5 s, then snapshots the threads.
  - After `SECS` it prints Task 1's per-thread lines (`tid`, `name`, `cpu_ms`, `vcsw`, `nvcsw`, from `ThreadStat` and
    `deltas`) and the total as a percentage of one core.
  - `--services` composes the git context host and the agent host as `apps/server/src/main.rs` does (read it first;
    `tools/*` mains are composition roots, standards §1.2) instead of `NoContext`/`NoAgents`.
  - `--idle` and a `cat` FILE are exclusive.
- `crates/jetty-term/benches/pipeline.rs` gains `select/search_10k_x_200`. It searches 10,000 history lines at
  200x50 for a pattern absent from them, in 512-row chunks as `router/queries.rs` does, so every line is visited. Its
  setup is `select/text_between_10k_x_200`'s.

- [ ] **Step 1: The failing tests** in `main.rs`'s test module:
  - `idle_and_cat_are_exclusive` (`--idle 30 f` is an error);
  - `idle_parses_terminals_services_and_cwd`;
  - `idle_defaults_to_one_sleeping_terminal`.
- [ ] **Step 2:** `cargo test -p jetty-drainbench` — FAIL.
- [ ] **Step 3: Implement.** The composition copies `apps/server`'s, with its config defaults (2 s watch poll, the
  agent adapters). Name the copied lines' source in a comment.
- [ ] **Step 4:** `cargo test -p jetty-drainbench` — PASS (name the counts); `cargo bench -p jetty-term --bench
  pipeline -- select/search --test` builds and runs once.
- [ ] **Step 5: Smoke run** (agent): `target/release/jetty-drainbench --idle 10 --terminals 2 --services --cwd "$PWD"`
  prints a line for `jetty-router` and for the context host thread. The real numbers are W5's.
- [ ] **Step 6: Commit** `perf(jetty-drainbench): headless idle measurement with the real context and agent hosts` and
  `test(jetty-term): bench a search over a full scrollback`.

---

### Task W4: The latency split trace (D11)

Opt-in. It answers "which stage holds the Δp50 gap" in the same owner session that measures it.

**Files:** see § Files.

**Interfaces:**
- `jetty-platform` gets a monotonic stamp in nanoseconds, from CLOCK_MONOTONIC, comparable across processes on
  Linux. Use the workspace's `rustix` (enable its `time` feature: no new crate, justified in the commit) or `nix`;
  check the feature names first. `jetty-core` stays pure.
- `ServerConfig::latency_trace: bool` and the client's `AppOptions` field are read from `JETTY_LATENCY_TRACE=1` in
  `apps/server` and `apps/client` only.
- Server: `crate::latency::KeyStamps`, pure, with stamps passed in.
  - The router records `key` when it queues bytes from a `Key` or `Text` for terminal `t`.
  - The session logs, once, the first update of `t` written after that stamp, at `info` on target `jetty_latency`:
    `t`, the update's `seq`, `key`, `queued`, `pushed`.
- Client: `crate::latency::FrameStamps`.
  - The connection reader stamps `received` for an update's `seq`.
  - The frame that applied it stamps `drawn` at the point `FrameDone` reports.
  - It logs `seq`, `received` and `drawn` on target `jetty_latency`.
- When off, the cost is one relaxed atomic load (or a `bool` field check) per event.
- `scripts/latency-split.sh LOG...` joins by `seq` and prints medians and p95 of `pushed − key`,
  `received − pushed` and `drawn − received`, with sample counts.
- The `jetty` probe preset sets `JETTY_LATENCY_TRACE=1` and copies the private root's server and client logs to
  `target/gate/latency-trace/`.

- [ ] **Step 1: The failing tests.**
  - `latency.rs` (server): `trace_off_records_nothing`, and `the_first_update_after_a_key_carries_its_stamp` (a key at
    t=1 and updates at t=3 and t=5 → one record (1, 3)).
  - The client's equivalent pair.
  - `scripts/tests/latency-split.test.sh` against a fixture log of three keys → the expected medians.
- [ ] **Step 2:** `cargo test -p jetty-server latency`, `cargo test -p jetty-ui latency`, `bash
  scripts/tests/latency-split.test.sh` — FAIL.
- [ ] **Step 3: Implement.** No allocation per event on the push or render path: preallocated records, one log line per
  key.
- [ ] **Step 4:** the Step 2 commands — PASS; `scripts/check.sh` green (name the counts).
- [ ] **Step 5: Commit** `feat(jetty-server,jetty-ui): opt-in latency trace from key to drawn frame` and
  `chore(scripts): latency-split.sh joins the traces`.

---

### Task W4b: The probe anchors the trace — one clock, every hop, per key (owner, 2026-12-08)

W4's split starts at the router and ends when the client's UI frame is built. It misses the two legs most likely to
hold the gap: key delivery to the client (and the client's wait for a frame), and paint → present → compositor. The
probe already holds the true ends: when it wrote the key (`UinputKeyboard::tap`) and when it saw the change
(`Frame::captured_at`). Both are `std::time::Instant`, which on Linux is CLOCK_MONOTONIC, the clock of W4's stamps. The
probe taps one key and waits for its pixels before the next (`probe.rs` `sample_while`/`wait_for`), so each key's trace
lines fall inside its own `[injected, seen]` window: a join by time, with no wire change and no key id.

**Files:** see § Files.

**Interfaces:**
- The probe writes, for the `jetty` target, one line per sample to `target/gate/latency-trace/probe-<n>.log` (the same
  `<n>` as that launch's `jetty-<n>.log`): `injected=<ns> seen=<ns>`, both monotonic nanoseconds. It converts an
  `Instant` to nanoseconds by one `(Instant, monotonic_ns)` pair taken at start (same clock; the pair's two reads are
  microseconds apart). `seen − injected` equals the sample's reported latency within 0.1 ms.
- Client (`crates/jetty-ui/src/latency.rs`, `ClientApp`'s `eframe::App::raw_input_hook`): when the trace is on and the
  frame's `RawInput` holds a key press or text, log `key_in=<ns>` once for that frame on target `jetty_latency`.
- Client, after the frame is built: a `painted` stamp taken in `jetty_render::TermCallback::paint` (it runs after
  tessellation, just before egui-wgpu submits). `jetty-render` takes no logging or tracing dependency and reads no
  environment: it stores the stamp (an injected clock, an atomic, only when on), and `jetty-ui` logs `painted` against
  the seqs that frame applied, on its next frame at the latest.
- Off: one `bool` check (or one relaxed atomic load) per event and per paint; no clock read, no allocation.
- `scripts/latency-split.sh --probe PROBELOG LOG`: for each probe sample, take the first client `key_in` and the first
  server `key` inside `[injected, seen]`, the server line's `seq`, and that `seq`'s client `received`, `drawn` and
  `painted`. It prints the median, p95 and sample count of each hop:
  1. key delivered (`key_in − injected`: kernel, compositor, the client's wait for a frame);
  2. client to router (`key − key_in`);
  3. server (`pushed − key`);
  4. wire (`received − pushed`);
  5. frame built (`drawn − received`);
  6. painted (`painted − drawn`);
  7. present to seen (`seen − painted`: submit, GPU, present, compositor, capture).

  Per sample the hops sum to `seen − injected`. A sample missing any stamp is counted as unmatched and printed as a
  count. Without `--probe`, W4's three-stage mode is unchanged.
- `scripts/perf-latency.sh`'s jetty split (W4's fix wave) passes each `probe-<n>.log` with its `jetty-<n>.log`.

- [ ] **Step 1: The failing tests.**
  - Probe: `samples_are_logged_in_the_monotonic_clock`. Use a fake keyboard and frame source, the state
    `only_evictions_while_sampling_are_reported` builds. Each line's `seen − injected` equals the sample's latency
    within 0.1 ms.
  - Client: `key_in_is_stamped_once_per_frame_with_a_key` (two presses in one frame → one line; a frame with no key or
    text → none) and `painted_follows_the_frame_that_applied_the_seq`, both with stamps passed in. Off → nothing.
  - `jetty-render`: the paint stamp is stored only when on (a unit test on the stamp holder, no GPU).
  - `scripts/tests/latency-split.test.sh` `t_probe_waterfall`: a fixture probe log and jetty log for three keys → the
    expected per-hop medians, and every sample's hops sum to its probe latency. Plus one sample with a missing
    `key_in` → `unmatched 1`.
- [ ] **Step 2:** `cargo test -p jetty-latency-probe --lib`, `cargo test -p jetty-ui latency`,
  `cargo test -p jetty-render`, `bash scripts/tests/latency-split.test.sh` — FAIL.
- [ ] **Step 3: Implement** per Interfaces.
- [ ] **Step 4:** the Step 2 commands — PASS; `scripts/check.sh` green (name the counts).
- [ ] **Step 5: Commit** `feat(jetty-latency-probe): log each sample's key and seen times in the monotonic clock`,
  `feat(jetty-ui,jetty-render): trace key arrival and paint`, `chore(scripts): latency-split.sh joins the probe's
  samples into a per-key waterfall`.

---

### Task W5: Headless, engine and switch baselines (agent; quiet machine)

These are the "before" numbers for W7–W14 and the first gate-grade run of ADR-0020's switch condition (D9).

**Files:** this plan, § "W5 results".

- [ ] **Step 1: Quiet machine.** `cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor /proc/loadavg`. Wait with
  the harness's wait tool, never a foreground `sleep`, up to 30 minutes for a load under 1.0; otherwise record NOT
  MEASURED and retry later. Never change the governor.
- [ ] **Step 2:** `cargo build --release --workspace`.
- [ ] **Step 3: Headless server path.**
  - `A=target/release/jetty-drainbench ROUNDS=5 scripts/bench-headless.sh` (`cat` plus every vtebench case).
  - `target/release/jetty-drainbench --runs 5 --thread-stats "$DATA"`.
  - `scripts/profile-headless.sh` for `cat`, `scrolling`, `scrolling_fullscreen` and `dense_cells`.
  - Symbol classes: E engine (`jetty_vt`), W wrapper (`jetty_term`, `jetty_pty`), D damage and wake, L libc and
    syscalls, S session snapshot and encode, C client decode, K unattributed kernel, O other.
- [ ] **Step 4: Criterion.** `cargo bench -p jetty-term --bench pipeline -- --save-baseline wave-base`, the same for
  `-p jetty-ui --bench grid_apply`, `-p jetty-render --bench prepare` and `-p vt-diff --bench feed`.
- [ ] **Step 5: Engine gate.** `target/release/vt-diff gate > target/vt-gate-wave.txt; echo "exit $?"`, then
  `target/release/vt-diff bench`.
- [ ] **Step 6: Switch, end to end.** `scripts/bench-ab.sh HEAD` (the A/A noise floor; record the load), then
  `scripts/bench-ab.sh 8530aaa`.
  - `8530aaa` is the parent of the switch `a5a465a`: the last `main` commit whose product runs on rio-vt.
  - The A/B bundles the switch, jetty-vt 09 and everything since. A "slower" row is recorded for W7, with the commits
    in the range that touch the slower path.
- [ ] **Step 7: Headless idle.** `target/release/jetty-drainbench --idle 30 --services --cwd "$PWD"` with
  `--terminals 1`, `10` and `30` (#97), three runs each.
- [ ] **Step 8: Record** under "W5 results":
  - `env_report`;
  - the medians, ranges and counts, with the old/new ratio beside the 2026-12-06 summary (information only);
  - per-thread CPU, switches and the kernel split;
  - top symbols per thread, by class;
  - every criterion id;
  - the engine gate report verbatim and its verdict ("ADR-0020 switch condition: PASS / FAIL (reasons) / NOT
    MEASURED");
  - both `bench-ab.sh` tables with verdicts;
  - the idle per-thread lines.

  #51 closes on this record.
- [ ] **Step 9: Commit** `docs(plans): v1 performance wave headless, engine and switch baselines`.

---

### Task W6: Owner Session 1 — baseline gate run and decisions

**Owner-present.** The executing session prepares and records; the owner runs the commands and keeps hands off.

**Files:** this plan, § "W6 results" and "Decisions after Session 1".

- [ ] **Step 1: Prepare** (agent): a clean, committed tree; `cargo build --release --workspace`; W0 Step 4's files;
  `mkdir -p target/gate`. Give the owner the exact commands below.
- [ ] **Step 2: Owner:** note the governor and run `sudo cpupower frequency-set -g performance`. Optionally run `sudo
  sysctl -w kernel.perf_event_paranoid=1`. Approve the screen-share dialog with one `LATENCY_TARGET=jetty
  REFRESH_HZ=120 scripts/perf-latency.sh`.
- [ ] **Step 3: Owner:**
  - `REFRESH_HZ=120 scripts/release-gate.sh` (idle and memory with the tray, every slice case plus `cat`, latency with
    the W4 trace);
  - `scripts/profile-windowed.sh scrolling`, and the same for each slice case that FAILs (`CALLGRAPH=1` if the sysctl
    was set);
  - `scripts/latency-split.sh target/gate/latency-trace/*`;
  - optionally, `IDLE_AGENT=1 scripts/bench-idle-mem.sh` (INFO).
- [ ] **Step 4: Owner restores:** `sudo sysctl -w kernel.perf_event_paranoid=2` (`cat` prints `2`) and the noted
  governor.
- [ ] **Step 5: Record:**
  - the `release-gate.sh` summary and folder, and each gate's table;
  - the INFO lines: two windows, Alacritty idle, tray RSS, per-thread idle, bytes per cell, the idle agent;
  - latency p50/p95 per terminal, Δp50, timeouts and evicted frames, and the split medians;
  - the top symbols per thread of each windowed profile.
- [ ] **Step 6: Decide, and record each decision with its numbers.** These rules are fixed now:
  - **Server-core cases.** For each failing case, headless (W5) within 5% of windowed → W7.
  - **Windowed-only cases.** Windowed more than 10% slower than headless:
    - if the client's renderer (`GridRenderer::prepare`, `build_row`, `write_buffer`, the ligature path when on) is
      ≥ 10% of client samples in that case's profile, W13's slot reduction becomes mandatory;
    - otherwise the client profile's top Jetty-owned costs become W7 C5 candidates.
  - **Latency.** Δp50 over one frame → W8, with the split as its evidence.
  - **Idle CPU over 0.20%.** The per-thread lines name the threads → W14, or W12 for the client connection poll.
  - **Server memory.** Idle over 10,000,000 B → an `smaps` breakdown (heap against thread stacks) → W14 candidates.
    Over the scrollback budget → W7 M1. Bytes per cell recorded for D7.
  - **Client memory** ≥ 100,000,000 B, or within 1,000,000 of it → an `/proc/<pid>/smaps` breakdown (heap, GPU driver
    and wgpu mappings, fonts and atlas).
    - A Jetty-owned excess becomes a W14 candidate, kept on an RSS A/B.
    - An excess outside Jetty-owned code (wgpu, the driver, egui) is a **stop and ask**.
  - **Tray:** the owner sets the tray RSS budget from the INFO line (D6).
  - **Information only:** two windows, Alacritty, the idle agent.
  - **Already passing:** a gate that passes here runs again in W16; no later task may regress it.
- [ ] **Step 7: Commit** `docs(plans): v1 performance wave Session 1 baseline and decisions`.

---

### Task W7: Throughput and memory — close the server-core gap (evidence-led)

**Interfaces:**
- Consumes: `bench-headless.sh`, `bench-ab.sh`, the `wave-base` criterion baselines, `vt-diff gate`, `bench`, `mem`
  and `fingerprint`, and the W5/W6 decisions.
- Produces: the ledger in § "W7 ledger" (candidate, evidence line, A/A and A/B tables or criterion `change:` lines,
  verdict).

**Acceptance (D5):** run `scripts/bench-ab.sh HEAD` (A/A) on a quiet machine, then `scripts/bench-ab.sh <base>`. Keep
the candidate per D5; otherwise `git restore <paths>`. Engine candidates also follow § Architecture's engine rules.
One candidate per commit, its numbers in the message.

**Candidates, in order, each only if its evidence holds:**
- **C1, release profile:** `[profile.release]` gains `lto = "thin"` and `codegen-units = 1`, keeping `debug = 1`.
  Always tried: `jetty-vt`'s generic grid and print code is instantiated across crate boundaries. *Cost:* slower
  release builds.
- **C2, damage and wake:** `DamageMap::mark`, `ClientDamage::mark`, crossbeam or futex symbols ≥ 3% of the reader
  thread's samples.
- **C3, the reader loop and adapter:** `jetty_term`/`jetty_pty` symbols ≥ 3% of the reader's samples, or
  `parse/<case>/term_state ÷ bare − 1` ≥ 3%. What W0 found:
  - `Instant::now()` per feed (`__vdso_clock_gettime` was 8.2% of `scrolling` in 2026-12-06's profile of the same
    loop);
  - `Feeder::route`'s per-batch `Vec`;
  - the event sink.

  `crates/jetty-pty/src/feed.rs` tests `the_sync_deadline_comes_from_the_last_parse` and
  `each_read_is_parsed_before_the_next_and_damage_is_signalled_once` keep passing, unless changed with a ruling. One
  clock read per batch moves the sync deadline by at most one batch's parse.
- **C4, the engine:** a `jetty_vt` symbol ≥ 3% self time in a failing case, or W5's engine gate FAIL on a payload.
  Profile with `cargo bench -p vt-diff --bench feed -- --profile-time 10 'feed/<payload>/jetty-vt'` under
  `perf record` (flat at paranoid 2). At most three iterations per payload.
- **C5, any other Jetty-owned code** at ≥ 3% self time in a failing case's profile, the client's included (W6).
- **M1, memory:** the engine leg above rio (D8), or the server scrollback over its budget. Compare `size_of` of the
  cell, the row and the history ring's per-row overhead with cols × 8 B. Measure each step by five
  `target/release/vt-diff mem jetty-vt` runs (median) and `vt-diff gate`. At most three iterations, then the owner
  (D8).
- **Rejected without measurement:** holding the terminal lock across reads (standards §1.4, the R52 contract pinned by
  `each_read_is_parsed_before_the_next_and_damage_is_signalled_once`); a 64 or 256 KiB batch cap (no effect, Plan A
  diagnosis).

- [ ] **Step 1:** For each selected candidate, write its evidence line in the ledger before changing code. A candidate
  that changes behavior first gets a failing unit test in the touched crate. Pure speed changes are pinned by the
  existing tests plus the A/B (plus unchanged fingerprints for `jetty-vt`).
- [ ] **Step 2:** Apply; `scripts/check.sh` green; A/B per D5; record; commit `perf(<crate>): …` with the numbers, or
  revert.
- [ ] **Step 3:** Re-run the criterion benches of every crate a kept candidate touched against `wave-base`. A hot-path
  regression over 10% needs its justification in the commit.
- [ ] **Step 4: Stop rule (to the owner).** Stop and write to the owner instead of continuing if the largest remaining
  share of a failing case is kernel read and poll time, or cross-core wake cost, on the reader thread. Its only
  measured remedy is a separate read thread (R52's rejected design, in tension with ADR-0011).
  - The evidence package: per-thread CPU and switches, the user/kernel split, the flat profiles, the windowed ratio,
    and a headless A/B of a read-thread variant built in a throwaway worktree (`scripts/new-worktree.sh
    v1-perf-exp`, never landed; ask the owner before deleting its branch).
  - The options, with costs: supersede ADR-0011 with a read thread, or a recorded waiver for the case.
  - Also stop after C4's or M1's third iteration without the gate, with the profiles.
- [ ] **Step 5:** When every server-core case passes headless by the margin W6 showed (headless gain ≥ windowed
  shortfall) and `vt-diff gate` reads PASS, record it and move on. The windowed proof is W16.

---

### Task W8: Latency — close the Δp50 gap (only if Session 1 failed it; otherwise record "not needed")

**Evidence:** W6's split medians and the client's windowed profile. Each candidate is tried only if the split names
its stage.
- **L1, server stage** (`pushed − key` median over 2 ms): the session's pacer may hold the first push after idle
  (ADR-0012's credit window). Extend `tests/pacing.rs` `idle_echo_is_pushed_without_waiting` to the case the split
  shows before changing the pacer.
- **L2, transport** (`received − pushed` median over 1 ms): the connection reader's wake path. W12 changes it, so do
  W12 first and re-measure.
- **L3, client stage** (`drawn − received` over one frame): repaint scheduling, the frame's CPU time (client profile),
  and the surface configuration through `NativeOptions::wgpu_options` (`egui_wgpu::SurfaceConfig { present_mode,
  desired_maximum_frame_latency }`). These are Jetty-owned options; the default is `LOW_LATENCY`. Each experiment is a
  build measured with `perf-latency.sh` in owner Session 1b.
- **Stop and ask:** a cause inside egui's or wgpu's present path that needs a patch to them (ADR-0002, ADR-0009).

- [ ] **Step 1:** Write the stage, its numbers and the hypothesis in § "W8 latency". A behavior change gets a failing
  test first.
- [ ] **Step 2:** Implement; `scripts/check.sh` green; `bench-ab.sh` reads "slower" on no case.
- [ ] **Step 3: Session 1b (owner):** `LATENCY_TARGET=jetty REFRESH_HZ=120 scripts/perf-latency.sh` per candidate
  build. Keep a candidate whose Δp50 improves by more than the A/A spread of two runs at the base. Commit `perf(<crate>):
  …` with the numbers.

---

### Task W9: Input is encoded without the terminal lock (D4)

Since jetty-vt 09, `router/input.rs` `encode_and_write` locks the terminal for every key, text, paste, focus report
and mouse event, so typing waits for the reader's current parse and stalls every client meanwhile.
`router/rerun.rs` locks it to read bracketed paste.

**Files:** see § Files. Find every `TerminalIo` implementation with `grep -rn "impl TerminalIo for" crates apps tools`
(at writing: `jetty-pty` `TerminalHandle`, `tests/isolation.rs` `PanickingIo`).

**Interfaces:**
- `jetty-vt`:
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct InputModes` (private fields: `Modes`, `KittyFlags`,
    `ScreenKind`), with `Default` matching a fresh terminal.
  - `Terminal::input_modes(&self) -> InputModes`.
  - `InputModes::{encode_key, encode_text, encode_paste, encode_focus, encode_mouse}` with `Terminal`'s signatures.
  - `Terminal::encode_*` delegate to them, so there is one implementation.
- `jetty-term`: `jetty_term::InputModes`, a newtype keeping `jetty_vt` types inside `jetty-term`.
  - Its `encode_*` take the wire types, as `TermState::encode_*` do today.
  - It has `bracketed_paste() -> bool`.
  - `TermState::input_modes()`; `TermState::encode_*` delegate.
- `jetty-pty`: `TerminalIo::input_modes(&self) -> jetty_term::InputModes`, which never takes the terminal lock.
  - The reader stores `state.input_modes()` in an `Arc<parking_lot::Mutex<InputModes>>` after every `feed` and every
    `flush_sync`, while it holds the terminal lock anyway. Spawn initializes it.
  - Lock order: terminal, then modes cell. Readers take only the modes cell, held for one copy.
- `jetty-server`: `encode_and_write` and `rerun.rs` use `input_modes()`. `Input` (raw bytes) is unchanged.

- [ ] **Step 1: The failing tests.**
  - `jetty-vt`, `input_modes_encode_like_the_terminal`: after feeding DECCKM set, a kitty flags push, the alternate
    screen and SGR mouse mode, each `InputModes::encode_*` gives `Terminal::encode_*`'s bytes. The state comes from
    the existing input tests that set DECCKM by feeding.
  - `jetty-pty/tests/pty.rs`:
    - `input_modes_follow_the_program`: a child prints `\e[?2004h` then sleeps → `io.input_modes().bracketed_paste()`
      becomes true within the liveness deadline.
    - `input_modes_never_take_the_terminal_lock`: hold `io.state().lock()` on the test thread, call `input_modes()` on
      another, and it returns within 1 s.
  - `jetty-server/tests/input.rs` `typing_does_not_wait_for_the_terminal_lock`:
    - Capture terminal `t`'s state `Arc` with a recording spawner wrapping `PtySpawner` (add it to
      `tests/common/mod.rs`, as `tests/isolation.rs` wraps real PTYs).
    - Hold its lock from the test thread, send `Key` for `x`, then `NewTab`. The 2-tab view arrives while the lock is
      held.
    - Release, and `x` reaches the program, with the screen check `key_events_type_a_command` uses.
- [ ] **Step 2:** `cargo test -p jetty-vt input_modes`, `cargo test -p jetty-pty --test pty input_modes`, `cargo test -p
  jetty-server --test input typing_does_not_wait` — FAIL (missing items; the server test times out on the view).
- [ ] **Step 3: Implement.** Then `grep -n "state().lock()" crates/jetty-server/src/router/input.rs
  crates/jetty-server/src/router/rerun.rs` finds nothing. Add `InputModes` to `docs/engineering/jetty-vt.md`'s input
  section, in one sentence.
- [ ] **Step 4:** `scripts/check.sh` green (name the counts); `cargo bench -p jetty-term --bench pipeline -- parse` and
  `cargo bench -p vt-diff --bench feed` against `wave-base`: no regression over 10%. The publication is one copy per
  read.
- [ ] **Step 5: Commit** `feat(jetty-vt): InputModes, a copy of what the input encoders read`, then
  `perf(jetty-term,jetty-pty,jetty-server): input is encoded from published modes, never under the terminal lock`.

---

### Task W10: The router never takes a terminal lock (Task 7, redone; D3)

Read `git show de07f59` first, for its design and tests; do not cherry-pick it. Today the router locks for `Scroll`
and `ScrollToBottom` (`router/commands.rs`), for `Resize` (`TerminalIo::resize` takes the lock), and per chunk for
`SelectText`, `SelectRange`, `Span` and `Search` (`router/queries.rs`). A long copy or search keeps the router busy
for its whole duration, and a held terminal lock stalls every client's commands.

**Decision (2026-12-06, carried):** the router keeps authorizing (`owned`, `shown_to`) and forwards terminal-state
commands to the client's session thread. That thread already waits on terminal locks without blocking its queued
messages (`lock_responsive`). A stuck lock then stalls only that client. Input stays on the router (W9: lock-free),
so every PTY write keeps one order. 2026-12-06's "mouse and key in either order" cost is gone.

**Files:** see § Files.

**Interfaces:**
- `client.rs`:
  - `pub(crate) enum TermOp { Resize { cols: u16, rows: u16 }, Scroll(i32), ScrollToBottom, SelectText { start: (i32,
    u16), end: (i32, u16), block: bool }, SelectRange { range: PosRange, block: bool }, Span { request: u32, at: Pos,
    kind: SpanKind, word_chars: String }, Search { request: u32, query: SearchQuery } }`.
  - `pub(crate) struct TerminalOp { id: TerminalId, io: Arc<dyn TerminalIo>, op: TermOp }`.
  - `Outgoing::Terminal(TerminalOp)`.
  - `Outbox::terminal(&self, op) -> bool`. An op counts against `MAX_QUEUED_MSGS` and `MAX_QUEUED_BYTES` like a
    counted message (plus `word_chars`' and the query's bytes). It returns false after the session ended or over a
    budget, and the router then drops the client (`drop_overflowed`).
- `router.rs`: `terms: HashMap<TerminalId, Arc<dyn TerminalIo>>`; `RouterMsg::TerminalPanicked(TerminalId)`, handled
  as `guarded_in`'s tail is today (kill, broadcast the notice).
- `session.rs`, `session/ops.rs`:
  - `deferred` holds `Show` and `Terminal` entries in arrival order.
  - `fn terminal_op(&mut self, op: TerminalOp) -> io::Result<()>`.
  - The session receives `selection_limit` and the router `Sender`.
- **Semantics.**
  - Resize calls `io.resize` (a failure logs at `warn`), then marks damage. It blocks this session, never the router,
    for at most one read's parse.
  - Scroll and ScrollToBottom take the lock with `lock_responsive`, then mark damage.
  - Selections, spans and search run `run_chunked` with `lock_responsive` per chunk, so queued messages flow between
    chunks. They answer `SelectedText` (the over-limit path as `send_selection` does today), `Span` or `SearchResult`.
  - Every request is answered exactly once and in request order. An answer the router still gives (a terminal not the
    client's; the retired `SelectTextAbs`) waits behind deferred ops.
  - Each op runs in `catch_unwind`. On a panic it sends `TerminalPanicked`, answers empty (`""`, `None` or `Gone`) and
    carries on.
  - An op carries its own `io`, so it applies to a terminal that is not visible.

- [ ] **Step 1: The failing tests.** State from `common::attach`; the lock-holding ones use W9's recording spawner.
  - `tests/session.rs`:
    - `router_stays_responsive_while_a_terminal_lock_is_held`: hold `t`'s lock; send `Scroll`, `SelectRange` and
      `Search` for `t`, then `NewTab`. The view arrives while the lock is held. Release; the answers arrive.
    - `resize_of_a_background_terminal_applies`.
    - `command_after_terminal_exit_is_harmless`.
    - `select_all_under_flood_completes`: `yes` running with a full 1,000-line scrollback; `SelectRange` from
      `oldest` to the last row → non-empty text within 2 s, and updates keep arriving.
    - `answers_keep_request_order`: `SelectRange` (own terminal), `SelectTextAbs`, `SelectRange` → `SelectedText` ×
      3 in order: text, `""`, text.
  - `tests/windows.rs` `terminal_op_after_tab_moved_is_harmless`; its state is
    `claimed_drop_moves_the_tab_to_the_claiming_window`'s.
  - `client.rs` unit `terminal_ops_count_against_the_queue_budget`.

  Existing tests that must keep passing: all of `tests/queries.rs`; `tests/session.rs`
  `copy_after_scrolling_returns_the_selected_text` and `select_all_over_the_frame_cap_keeps_the_window_connected`;
  `tests/pacing.rs` `large_paste_does_not_block_router`; `tests/isolation.rs`; the session unit test
  `queued_messages_are_written_while_waiting_for_a_terminal_lock`. `tests/security.rs`'s budget test is adapted as
  `de07f59` did, with its assertions unchanged.
- [ ] **Step 2:** `cargo test -p jetty-server --test session`, `--test windows terminal_op_after`, `--lib
  terminal_ops_count` — `router_stays_responsive…` FAILS; the unit test fails to compile. Record which guards already
  pass.
- [ ] **Step 3: Implement.** Then `grep -n "state().lock()\|\.resize(" crates/jetty-server/src/router.rs
  crates/jetty-server/src/router/` finds no terminal-state lock and no `TerminalIo::resize`. The master lock inside
  `foreground_is_shell` remains: it is held for one ioctl. `grep -n "catch_unwind" crates/jetty-server/src/` names
  the session's containment.
- [ ] **Step 4:** `cargo test -p jetty-server` — PASS (name the counts). Correct `tests/isolation.rs`'s barrier comment
  if its reasoning changed.
- [ ] **Step 5:** Record W5's `select/text_between_10k_x_200` and `select/search_10k_x_200` as the stall bound for the
  requesting client.
- [ ] **Step 6: Commit** `perf(jetty-server): terminal-state commands run on the client's session thread`. The owner
  then deletes `plan/v1-perf-task7-parked`.

---

### Task W11: No allocation per push (Task 8, carried)

Each push builds a new frame `Vec` (`jetty_protocol::write_msg`) and fresh run strings: `RowBuilder::flush` clones the
current run, and `finish` allocates the run vector (#27).

**Files:** see § Files.

**Interfaces:**
- `jetty-protocol`:
  - `pub fn write_msg_buf<W: Write, T: Serialize>(w: &mut W, msg: &T, buf: &mut Vec<u8>) -> io::Result<()>`: the
    same bytes and errors as `write_msg`, which delegates to it.
  - It checks `body > MAX_FRAME` before writing any byte (`InvalidData`).
  - `pub const FRAME_BUF_KEEP: usize = 1024 * 1024`; `pub fn recycle_frame_buf(buf: &mut Vec<u8>)`: after a frame
    larger than `FRAME_BUF_KEEP`, it replaces the buffer with one of 64 KiB capacity.
  - `RowBuilder::finish_into(&mut self, index: u16, row: &mut EncodedRow)`; `finish` delegates.
- `jetty_term::encode_rows(raw, builder, out)` keeps its signature, but **replaces** `out`'s contents, reusing its rows.
- The session owns one frame buffer, and every session write goes through `write_msg_buf` with it (`write_update`,
  `write_or_drop(_with)`, `write_latest`, `closing`, `lock_responsive`, W10's op answers). `recycle_frame_buf` runs
  after each write.

- [ ] **Step 1: The failing tests.**
  - `framing.rs`: `write_msg_buf_matches_write_msg_and_reuses_capacity`,
    `write_msg_buf_rejects_an_oversized_frame_before_writing`, `frame_buffer_shrinks_after_a_large_message`.
  - The `jetty-term` encode tests (find the module holding `encode_rows`' tests under `crates/jetty-term/src/tests/`):
    `encode_rows_reuses_buffers`. Encode a styled screen twice into the same `out`: every run's `text.as_ptr()` is
    unchanged. Then encode 5 rows, then 24, and the text still equals the screen.
- [ ] **Step 2:** `cargo test -p jetty-protocol framing`, `cargo test -p jetty-term encode_rows_reuses_buffers` — FAIL.
- [ ] **Step 3: Implement.** The session's split and drop tests keep passing: `oversized_update_is_split_not_dropped`,
  `unframeable_single_row_is_dropped_and_nothing_counts_as_written`,
  `oversized_selected_text_is_answered_with_an_empty_one`, `other_write_errors_end_the_push`.
- [ ] **Step 4:** `cargo test --workspace` — PASS (name the counts); `golden.rs` unchanged and passing.
- [ ] **Step 5:** `cargo bench -p jetty-term --bench pipeline -- update frame` against `wave-base`.
- [ ] **Step 6: Commit** `perf(jetty-protocol,jetty-term,jetty-server): reuse frame and row buffers across pushes`.

---

### Task W12: The client's connection reader blocks instead of polling (Task 9, carried)

`crates/jetty-ui/src/conn.rs` wakes every 100 ms (`POLL`) and sets the socket's read timeout on every call
(`SocketTransport::recv_timeout`), only to notice a dropped `Connection`; `Drop` already shuts the socket down. Each
window is a process (ADR-0014), so these wakeups add up per window.

**Interfaces:**
- `Transport::recv(&self) -> io::Result<ServerMsg>` replaces `recv_timeout`. It blocks until a message; end of
  stream, including after `close`, is `UnexpectedEof`.
- `Transport::close(&self)` becomes required and must wake a blocked `recv`.
- `POLL` is removed; `SocketTransport::new` sets no read timeout.
- `read_loop` checks `stop` after each message, and returns without changing the state on an error after `stop`.

- [ ] **Step 1: The failing test** `close_wakes_a_blocked_reader`: a fake whose `recv` blocks until `close()`; script
  `Welcome`, wait for `Ready`, drop the `Connection` → its `returned` channel fires within 1 s, after exactly one
  `recv` following `Welcome`. Convert the existing fakes to the blocking `recv`, keeping every assertion.
- [ ] **Step 2:** `cargo test -p jetty-ui conn` — FAIL (does not compile).
- [ ] **Step 3: Implement.** **Step 4:** `cargo test -p jetty-ui` — PASS (name the counts).
- [ ] **Step 5: Commit** `perf(jetty-ui): connection reader blocks until a message or close`.

---

### Task W13: Renderer — no rebuild on a viewport change, one write per run of rows, slots on evidence (Task 10, carried)

Starts after polish B's ligatures have landed (D1). It covers both row paths, ligatures off and on.
`GridRenderer::prepare` rebuilds every row when `viewport_px` changes, although instance positions are in pixels.
`rebuild_rows` issues one `write_buffer` per row. Each cell has `SLOTS_PER_CELL = 7` instances.

**Interfaces:** `PrepareStats::row_writes: u32`. Both `rows_rebuilt` and `row_writes` count every pass of one
`prepare`, `until_stable` re-passes included. A viewport-only change rewrites the uniform and the clear instance and
rebuilds no rows. `benches/prepare.rs` gains `prepare/full_200x50_ligatures` and `prepare/one_row_200x50_ligatures`
when a ligature font is installed (`fc-list`), and otherwise prints the skip; polish's D7 asked this wave to measure
them.

- [ ] **Step 1: The failing tests** in `gpu_smoke.rs` (`#[ignore]`, with the setup of `renders_grid_offscreen`):
  - `viewport_change_rebuilds_no_rows`;
  - `contiguous_dirty_rows_are_one_write` (`{0,1,2}` → 1, `{0,2}` → 2, epoch unchanged).

  Keep passing: polish B's ligature tests (planned there as `ligatures_off_builds_identical_instances` and
  `joined_run_draws_once_and_covered_cells_keep_backgrounds`; not on `main` at writing, so W0 finds the landed names).
- [ ] **Step 2:** `cargo test -p jetty-render --test gpu_smoke -- --ignored` — the two new tests FAIL.
- [ ] **Step 3: Implement.** Split `full` into `rebuild` (atlas epoch, grid dimensions, capacity) and
  `viewport_changed`. Build consecutive dirty rows into `scratch` and write each run once, in both modes.
- [ ] **Step 4:** the Step 2 command — PASS (name the counts); `cargo bench -p jetty-render --bench prepare` against
  `wave-base`.
- [ ] **Step 5: Slot rule (fixed).**
  - Reduce `SLOTS_PER_CELL` from 7 to 2 only if W6 made it mandatory, or W16's first run fails a gate with the client
    implicated. The design: one cell instance (background, underline and strike from flags) and one glyph instance;
    box characters are rasterized into the atlas.
  - Otherwise comment on #27 with W6's profile share and `prepare/full_200x50`, and stop.
- [ ] **Step 6: Commit** `perf(jetty-render): viewport changes skip row rebuilds; one buffer write per run of rows`.

---

### Task W14: The feature waves' costs (#106, #97, #89, #131), evidence-led (D13)

Measure each item with its tool; fix it only where the threshold (fixed now) is crossed. Each fix is one commit with
a test that pins the behavior, plus an A/B: headless idle for idle items, criterion or `bench-ab.sh` for the hot
path, an RSS A/B for memory. Each unfixed item's number goes on its issue. An item needing the owner is an INFO run in
W16, or stays NOT MEASURED on its issue.

**Thresholds:**
- **Idle:** a thread above 15 ms CPU per 30 s idle (a quarter of the 0.20% budget) in W5's or W6's per-thread lines.
- **Render loop:** a Jetty-owned function ≥ 1% of client samples in a W6 windowed profile.
- **One-time UI-thread work:** more than one frame (8.3 ms at 120 Hz).
- **Memory:** a Jetty-owned share W6 names above 1,000,000 B, or tray RSS over its D6 budget.
- **Message rates:** more than one tray menu re-send per 100 ms while titles change continuously.

| Item | Measured by |
|---|---|
| #106 m10, the capability scan and segmented advance in `TermState::feed` | `grep` first: likely gone with jetty-vt (the feed is one `term.feed` call); record and close the item |
| #106 the router's 500 ms poll, the status ioctl per terminal, `poll_busy_all` titles per client (m40) | W5 headless idle at 1/10/30 terminals (`jetty-router` thread) |
| #106 agent host 250 ms polling, idle `claude` | W6 `IDLE_AGENT=1` (owner) |
| #106 `activity_view` per-row `String` per frame; m4 status message cloned twice | W6 windowed client profile with the activity panel open (owner), else NOT MEASURED |
| #106 `OutputActivity` bump per batch | standards §1.4 allows one relaxed atomic per batch: record only |
| #97 the context thread at 30 terminals, the 2 s watch poll | W5 headless idle with `--services --terminals 30` in a repository |
| #97 tab bar and switcher per-frame allocation | W6 client profile |
| #97 double locate per new terminal, a second `/proc` read | a counting `ContextSpawner` in `tests/context.rs`: locates per new terminal (fix if > 1) |
| #89 the first fallback miss scans every face | timing the first `get_font_matches` miss per family (a test-only timing in `jetty-render`, 16 fallbacks) |
| #131 tray RSS and binary size | W6 INFO; `ls -l target/release/jetty-tray` |
| #131 tray menu re-send rate | a server test with a fake helper, counting layout pushes while a terminal retitles in a loop |
| #131 Overview rebuild at many workspaces and terminals; preview full-screen pushes | a `tests/overview.rs` count of bytes per preview update after the first; Overview rebuild timed in a unit test at 20 workspaces × 10 terminals (fix if > 1 ms) |
| #131 `jetty-dbus` decode allocation growth | its robustness issue owns it: out of scope |

- [ ] **Step 1:** Measure every row and record it in § "W14 ledger".
- [ ] **Step 2:** For each row over its threshold: a failing test first, the fix, `scripts/check.sh`, the A/B, and
  commit `perf(<crate>): …`.
- [ ] **Step 3:** Comment on #89, #97, #106 and #131 with each item's number and outcome (only the owner posts; prepare
  the text in the plan if the session cannot post).

---

### Task W15: Rebase before the closing gate

- [ ] **Step 1:** `git tag -f pre-rebase-backup HEAD` (in the worktree); `git -c rerere.enabled=false -c
  rerere.autoupdate=false rebase main`.
- [ ] **Step 2:** Compare `git diff --name-only $(git merge-base main pre-rebase-backup) main` with § Files. Read every
  file both sides changed, and carry another plan's router terminal commands into W9's input path or W10's ops.
- [ ] **Step 3:** `scripts/check.sh` green (name the counts). `scripts/bench-ab.sh pre-rebase-backup` (after an A/A)
  reads "slower" on no case; `target/release/vt-diff gate` reads PASS; W5's headless idle at 10 terminals is no
  worse than W7–W14's last. A regression is located before W16.

---

### Task W16: Owner Session 2 — closing gate, results, docs, landing

**Owner-present** for Steps 1–3.

- [ ] **Step 1: Prepare** as W6 Step 1, on the rebased tree.
- [ ] **Step 2: Owner:** the governor as in W6; `REFRESH_HZ=120 scripts/release-gate.sh`; INFO runs W14 needs; restore
  the governor.
- [ ] **Step 3: Verdict.** Every gate in § Gates passes:
  - `release-gate.sh` exits 0 with three PASS rows;
  - the tray RSS is within its budget;
  - W15's `vt-diff gate` PASS and switch A/B are recorded.

  Any failure: record it, go back to W7/W8 (or the owner decision it calls for), and repeat this task.
- [ ] **Step 4: Record** "W16 closing gate" (W6's tables), the Rulings ledger, and the ADR-0020 line ("switch speed
  and memory condition: PASS on <date>, `<sha>`"). The `cat` waiver closes on the §6 bar: record "Waiver closed
  (`<sha>`)" with the numbers in § Results, and comment the same on #27.
- [ ] **Step 5: D7, if it holds:** the product spec §6 server memory bound (the owner's text), the `bench-idle-mem.sh` budget,
  `release-gate.sh`'s threshold text and `release-gate.test.sh`.
- [ ] **Step 6: Docs.**
  - **A new ADR** (`docs/adr/NNNN-server-threading.md`, the next free number at merge) supersedes ADR-0011; ADR-0011
    changes only its status line. It states the server's threads and rules as they stand:
    - per terminal, the reader/parser (each read parsed under the terminal lock, then the input modes published) and
      the writer, plus short-lived kill and reap threads;
    - per client process (ADR-0014), a reader and a session thread. The session owns every write to its socket and
      runs terminal-state ops (resize, scroll, selection, span, search) with their panics contained;
    - bounded client queues;
    - the router: it owns the model and the handles, authorizes commands, encodes input from published modes (W9),
      and never takes a terminal lock or writes a socket;
    - the `jetty-persist` writer; the git context host thread and its `git` subprocesses with timeouts (ADR-0028); the
      agent host thread and hook listener (ADR-0019); the config watch thread; the accept thread with its
      per-connection handshake threads; the per-window close threads;
    - the `jetty-tray` helper process (ADR-0021).

    It keeps ADR-0011's rejected alternatives and R52's reasoning by reference.
  - ADR-0002 and ADR-0009 status lines: latency confirmed for the v1 client (`<date>`, Δp50), if the gate passed.
  - Standards §3: name the hot-path benches (`jetty-term` `pipeline`, `jetty-ui` `grid_apply`, `jetty-render`
    `prepare`, `vt-diff` `feed`).
- [ ] **Step 7: Issues** (prepare the comments, naming the results section and the sha):
  - #27 lists each item's outcome;
  - #5, #3, #4, #89, #97, #106 and #131 close or keep their remainder;
  - every deferred finding gets its own issue, linked here.
- [ ] **Step 8: Commit** `docs: Plan B results, gate closed` (stage by path). When the owner asks: `bash
  scripts/land.sh` from the worktree; report `land: LANDED <sha>` and check `git merge-base --is-ancestor <sha>
  main`. Close the issues by hand with that sha. Remove the worktree and branch as separate commands, without
  `--force`.

---

## Results

### Status (2026-12-08)

- **On `main`:** Tasks 0–3 and 6 (§ Done).
- **Parked:** Task 7 at `plan/v1-perf-task7-parked` (`de07f59`; gate green there at 743 passed, 0 failed, on a base
  337 commits old). It is redone as W10 (D3).
- **Landed with the tooling segment (2026-12-09, owner):** W0 (no mismatch), W2, W3, W4, the tooling review's fix
  wave, and W4b (added 2026-12-08, owner). Polish B and the input plan are on `main`, so D1 is met.
- **W1 on `plan/v1-perf-w1`, not landed (2026-12-09):** `b890779` (jetty-server), `481a84c` (jetty-ui); gate Passed:
  2698, Failed: 0, Ignored: 19, equal to before the split.
- **Not started:** W5–W16.
- **Measured informally while refreshing** (2026-12-08, `vt-diff mem`, release build, load 7–8, not gate-grade): § D8.
- **NOT MEASURED at writing:** every gate on today's tree; the engine gate; the switch A/B; tray RSS; client RSS since
  ADR-0014; idle CPU with the context host and tray; latency since jetty-vt 09.

### 2026-12-06 baselines (stale; for comparison only)

Measured on `plan/v1-performance` at `main` `ac14aa3` (alacritty_terminal 0.26, release, 103x28, 10,000 scrollback,
load about 0.75). Full tables, per-thread profiles and buckets are in git (this file at `72f6b88`).

| measure | value |
|---|---|
| headless `cat` 100 MB drain (median, range) | 848.8 ms (830.0–868.5) |
| headless `scrolling` and the four region cases | 149–151 ms median |
| headless `cursor_motion`, `dense_cells`, `light_cells`, `medium_cells`, `scrolling_fullscreen`, `sync_medium_cells`, `unicode` | 4–8 ms median |
| reader thread share of CPU, `cat` | 99% (session 2.6 ms per 100 MB) |
| reader kernel share (estimated): `cat`, `scrolling`, `scrolling_fullscreen`, `dense_cells` | 20%, 74%, 58%, 31% |
| reader voluntary switches in 10 s of `scrolling` | 1,290,602 |
| criterion `parse/<case>/bare` (alacritty) | 3.4–5.9 ms per ~1 MiB |
| wrapper overhead `term_state/bare − 1` | 7.9%–19.0% |
| `update/full_200x50`, `frame/full_200x50` | 326.17 µs, 51.20 µs |
| `select/text_between_10k_x_200` (one lock hold) | 9.16 ms |
| `apply/full_200x50`, `apply/one_row_200x50` | 45.74 µs, 891.4 ns |
| `prepare/full_200x50`, `prepare/one_row_200x50` | 340.18 µs, 7.254 µs |

### W5 results: headless, engine and switch baselines
_W5._

### W6 results: Session 1
_W6 Step 5._

### Decisions after Session 1
_W6 Step 6._

### W7 ledger
_Candidate, evidence, A/A and A/B or criterion lines, verdict._

### W8 latency
_Stage, numbers, hypothesis, verdict per candidate; or "not needed"._

### W14 ledger
_Item, measurement, threshold, outcome._

### W16 closing gate
_W16._

## Rulings ledger

_Deviations from this plan, with the reason and the cost if wrong._

2026-12-06 to 2026-12-07 (Tasks 0–6):
- Task 0: base `main` `ac14aa3` contains the fixes plan (ADR-0015) and the shell-integration plan (ADR-0016); then
  `PROTO_VERSION = 5`. *Superseded:* W0 records today's value (10 at writing).
- Baselines (Tasks 1, 2) were measured after rebasing onto `main` with the shell-integration plan landed. *Stale:* the
  engine has changed since (§ What is stale).
- Task 2: the `dense_cells` payload is vtebench's verbatim, including its background index reaching 355 — cost if
  wrong: none for ratios.
- Task 1: `bench-headless.sh` prints per-case min/max sample ranges. *Still used* by `bench-ab.sh`'s rule.
- Landed in steps (Tasks 0–3 and baselines at `fccc12f`; Task 6 later), by owner instruction and the 2026-12-07 pause
  — cost if wrong: none, each landing ran the gate.
- Task 5 deferred: no quiet machine. *Carried* as W7.
- Task 7 Step 5 decided from Task 2 (9.20 ms ≤ 16.7 ms, no chunking). *Superseded:* jetty-vt 09 chunks every query.
- Task 6: the slow-store test proves responsiveness structurally, without a wall-clock bound (`12efd3e`).

2026-12-08 (refresh):
- R1: the refresh brief said Tasks 0–5 were on `main`. `git log` and § Results show Tasks 0–3 and 6 landed, and Tasks
  4 and 5 never started. This plan follows the repository.
- R2: old tasks keep their numbers in § Done; the wave is W0–W16 (§ Task map), so "Task 7" in older commits and
  issues stays unambiguous.
- R3: the D8 memory figures were measured on a busy machine (memory growth is not load-sensitive, but the run is not
  gate-grade by jetty-vt 07's rules). They justify D8 and are not a verdict.

2026-12-08 (wave, W0 and tooling):
- R4 (W0): every Step 3 fact holds at `d8bf29d`; `PROTO_VERSION` 10; `perf_event_paranoid` 2; 12 vtebench cases;
  Alacritty 0.17.0; all open `perf` issues are in § Issues. Polish B and the input plan are unlanded, so only W2–W4 ran.
- R5 (W2 Step 1, D6's fallback): the tray helper is **NOT MEASURED** in the idle gate. A bench tray takes no shared bus
  name and sends nothing at start. But it inherits `DBUS_SESSION_BUS_ADDRESS`, which a private `XDG_RUNTIME_DIR` does not
  hide, so it would put a second icon in the owner's tray. `TRAY_RUNS=1` turns the tray run back on, safe only under a
  private bus (e.g. `dbus-run-session`). *Cost if wrong:* the idle gate misses the tray's CPU.
- R6 (W3): `--services` gives the Claude Code adapter no hook command. Its global integration is then absent, and the
  bench can never write the owner's Claude Code settings. The consent store and the hook socket live in the bench's temp
  directories. *Cost if wrong:* none to the idle numbers. The hook listener does not poll.
- R7 (W4): adding `ServerConfig::latency_trace` touched every literal site (tests, `jetty-tray`, `jetty-drainbench`),
  and rustix's `time` feature (which gates `clock_gettime`, no new crate) went in the root `Cargo.toml`. Both apps let
  target `jetty_latency` reach the log only when the trace is on, whatever `JETTY_LOG` says. *Cost if wrong:* none.
- R8 (review of W2–W4): it ran now rather than only at W16, because the tooling can land alone (§ Base). One fix wave
  addressed every Important finding:
  - the split names what it does not cover: client input → router, and paint → present → compositor (`--probe-p50`
    prints the remainder);
  - evictions count only while sampling;
  - the idle gate cannot abort on SIGPIPE;
  - a failed Jetty launch names its log;
  - `IDLE_AGENT=1` seeds the private consent store with "never", so no dialog can write the owner's Claude Code
    settings.

  Deferred findings: #138, #139, #140. *Cost if wrong:* one extra review seat.
- R9: no client-side "key sent" stamp. The split starts at the router, and the owner decides whether Session 1 needs
  the client-input leg measured rather than inferred.
- R10 (owner, 2026-12-08): W4b added after R9. The probe anchors the trace, so Session 1 measures every hop per key
  instead of inferring two legs from medians. It does not depend on W1 and runs before W5.
- R11 (W4b review): the split excludes a sample whose stamps are out of order (for example a stale server key inside
  the window) and prints the count, rather than joining it. Trace log lines are written at the frame's end, never
  between a key's arrival and its handling. Not done: a double `key_in` after an occluded window becomes visible, and
  `--samples` labels by pair index. Neither occurs in a probe run. *Cost if wrong:* hand-run traces may mislabel a
  sample.
- R12: `text_is_typed_as_given` fails now and then under load at `d8bf29d` too (7 of 100 there, 3 of 100 on the branch,
  run side by side): pre-existing, #151. serde 1.0.229 was yanked upstream during the wave: #152.

2026-12-09 (W1):
- R13: the "`ClientApp::new` tuple-let" #99 names had moved to `reload_settings`; it became two named lets there.
  `ClientApp::new`'s own justified `#[allow(clippy::too_many_lines)]` stays: W1 and #99 name only the two expects.
- R14: "each touched module under about 400 lines" binds the modules that receive code; `router.rs` (1022 → 944),
  `app.rs` (1205 → 1203) and `app/commands.rs` (688 → 652) shrank but stay over it. `router/launch.rs` is 398.
- R15: Focus, SelectTab, MoveTab, SetRatio and the two promotions stay one-call `self.model` arms in `Router::command`
  rather than wrappers in `router/layout.rs`, which holds the layout commands that read a folder (NewTab, Split,
  ToggleScratch). *Cost if wrong:* six pass-through methods later.
- R16: the Move Tab helpers left in `app/commands.rs` (callers in `app/workspaces.rs`) predate W1: #175.
