# jetty-vt 07, Performance: speed and memory gate. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `vt-diff` measures `jetty-vt` beside rio-vt and alacritty (`bench`, `mem`), and a `vt-diff gate` command
decides design §7's speed and memory gate (PASS, FAIL or NOT MEASURED) against rio-vt as Jetty builds it, with an A/A
noise floor and a quiet-machine check; a measured FAIL is closed by measured fixes in `jetty-vt`.

**Architecture:**
- Two `vt-diff` library modules: `measure` (07 owns it; plan 01 moved `bench`, `mem` and `rss_kib` there) holds a
  `Feeder` (one engine behind `engine::Engine`, built from an `EngineKind`), the Plan B payloads, timing samples,
  the `bench-ab.sh` verdict rule and an in-process A/B over every payload; `gate` (new) reads the machine's state
  and decides the gate from the measurements as a pure function. Only `src/main.rs` prints, spawns processes and
  sets the exit code.
- Speed is an in-process A/B: rio-vt (A) and `jetty-vt` (B) in one release binary, fed the same payload, rounds
  interleaved (odd A then B, even B then A), so drift and cache warmth hit both. The A/A run is rio against a second
  rio. Memory is RSS growth in a fresh child process per run (`vt-diff mem <engine>`), five runs per engine,
  alternating.
- Fix tooling: a criterion bench (`tools/vt-diff/benches/feed.rs`) for before/after baselines of one payload, and
  `vt-diff fingerprint` (a hash of the engine's whole final snapshot per payload), which proves a fix changed speed
  and not behavior.

**Tech Stack:** Rust 1.100, edition 2024; `vt-diff` (rio-vt from the owner's fork at `b054f409`, alacritty_terminal
0.26, `jetty-vt`); `criterion` 0.8 (workspace dependency already, used by `jetty-term`) as a `vt-diff`
dev-dependency. No new workspace dependency.

**Spec:** [the jetty-vt design](../specs/2026-12-07-jetty-vt-engine-design.md) §2 (anti-goals), §3.2 (memory), §7
(the switch gate); [the roadmap](2026-12-08-jetty-vt-roadmap.md) (row 07; Contracts); [plan 01](2026-12-08-jetty-vt-01-foundation.md)
§ Interfaces for later plans and § `vt-diff` modules; [standards](../../engineering/standards.md) §6 (performance
discipline); [the inventory](../specs/2026-12-07-vt-engine-inventory.md) § Design constraints (memory, speed).

## Global Constraints

- **Worktree:** `/home/ben-page/Solutions/jetty-vt-07` on branch `plan/vt-07`, created by the run from
  `plan/vt-plans`. Never push, never post to GitHub, never touch `main` or any other worktree; land only as the run
  or the owner directs.
- **Depends on** plans 01, 02 and 04 being in the base (Task 1 Step 1 checks). 06 runs beside this plan and owns
  only `query/*`, `ops/marks` and its corpus files.
- **Scope (roadmap row 07):** `tools/vt-diff/src/measure.rs`, `src/gate.rs`, `benches/feed.rs`; the CLI lines for
  them in `src/lib.rs` and `src/main.rs` (§ Deviations 2); `docs/engineering/jetty-vt.md` (one section); this plan
  file (Results, Rulings, Deviations). Engine modules under `crates/jetty-vt/src/` only for a measured fix (Task 8),
  each keeping its owner's tests green. **No product crate** (`jetty-term`, `jetty-server`, `jetty-protocol`,
  `jetty-ui`, apps) is touched.
- **The gate (design §7, verbatim):** "on a quiet machine: **baseline:** rio-vt as Jetty builds it at the switch
  (today 0.5.32 plus the two fixes, from the owner's fork); **engine speed:** … On every Plan B payload, `jetty-vt`
  must not be "slower" by `scripts/bench-ab.sh`'s rule (median ratio above 1.10 with its minimum above the
  baseline's maximum), after an A/A run sets the noise floor (standards §6); **memory:** … on the 10,000-line,
  103-column measure `jetty-vt` uses no more than the baseline, and stays within the 34.72 MB budget".
- **Exact values:** slower = B/A median ratio `> 1.10` and B's min `>` A's max; faster = ratio `< 0.90` and B's max
  `<` A's min; anything else "no measurable change" (`scripts/bench-ab.sh` header). Quiet = CPU governor
  `performance` and 1-minute load average `< 1.00`, read before and after the run (`scripts/bench-common.sh`
  `preflight`, `MAX_LOAD` default 1.0). Grid 103x28, scrollback 10,000 (`vt_diff::SCROLLBACK`). Default rounds 5
  (`bench-ab.sh`'s `ROUNDS`), at least 3; one sample = 8 feeds of the ~1 MiB payload after one warm-up feed. Memory:
  200,000 lines (`"{i}\r\n"`), 5 child-process runs per engine, medians compared; budget 34,720,000 bytes
  (10,000,000 + 10,000 × 103 × 24, the v1 performance plan's server budget).
- **Not measured is not a verdict.** A debug build, a machine that is not quiet before or after, or an A/A run that
  reads "slower" or "faster" on any payload gives NOT MEASURED. Never change the CPU governor, stop other
  processes, or set `ALLOW_NOISY` to get a verdict.
- **Fixes are measured** (standards §6): a fix lands only with a gate-grade before and after (criterion baseline
  comparison, unchanged fingerprints, a gate re-run on a quiet machine), numbers in the commit body.
- Library code follows standards §2, the Rust API Guidelines and plan 01's Global Constraints: cohesive modules with
  one responsibility (`measure` measures, `gate` decides, only `main.rs` prints); enums over flags (`Verdict`,
  `GateVerdict`, `Build`); workspace lints; comments only where the code cannot say it, the method in
  `docs/engineering/jetty-vt.md`; typed errors (`vt_diff::Error`), no
  `unwrap`/`expect` outside tests except a documented invariant (`#[expect(clippy::expect_used, reason =
  "invariant: …")]`), `#[must_use]` on constructors and pure results, rustdoc on public items, `pub` only for
  `main.rs`, `tests/` and `benches/`, private otherwise. Float tests compare with a tolerance (`(x - y).abs() <
  1e-12`), never `assert_eq!` on `f64` (`clippy::float_cmp`).
- Gate before every code commit: `scripts/check.sh`, reported as "Passed: N, Failed: 0" (sum of the `test result:`
  lines). Show every new test failing once before it passes. Conventional Commits scoped `vt-diff`, `jetty-vt`
  (fixes: `perf(jetty-vt): …`), `docs(jetty-vt)` or `docs(plans)`; authored
  `Ben Page <744035+ben-page@users.noreply.github.com>` (configured; never write git config); staged by path, never
  `git add -A`/`.`, never `git stash`; every message ends with a blank line and
  `Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm`.

## Review Focus

1. **A debug build measured as if it were release** (`cargo run -p vt-diff -- gate` without `--release`) reads as a
   huge slowdown. Expected: NOT MEASURED, reason `debug build (run with --release)`. Task 3
   `debug_build_is_not_measured`.
2. **The load rising during the run** (quiet before, busy after) must not yield a verdict. Task 3
   `load_after_the_run_counts`.
3. **A noisy A/A on one payload only**, with a clean A/B everywhere, is still NOT MEASURED, and a NOT MEASURED never
   hides behind a PASS or a FAIL. Task 3 `noisy_aa_on_any_payload_is_not_measured`,
   `not_measured_wins_over_fail`.
4. **A slower median with overlapping ranges** (ratio 1.30, B's min below A's max) is "no measurable change", and a
   ratio of exactly 1.10 is not "slower". Task 2 `slower_needs_both_the_ratio_and_disjoint_ranges`,
   `ratio_at_the_threshold_is_no_change`.
5. **A machine without cpufreq** (no governor file: a VM) or a malformed `/proc/loadavg` gives NOT MEASURED or a
   typed error, never a panic or a PASS. Task 3 `missing_governor_is_not_quiet`, `malformed_loadavg_is_an_error`;
   Task 1 `mem_line_parse_rejects_other_text` (a child's unexpected output is an error, never 0 KiB).

---

## Deviations from plan 01's interfaces (for the owner)

The `jetty-vt` public API and every crate-internal contract are used as plan 01 pins them; no deviation there. In
`vt-diff`:

1. **`Which` is replaced by `conformance::EngineKind`** (`Alacritty`, `Rio`, `JettyVt`, with `ALL` and `name()`, plan
   01 Task 8). A third engine would otherwise mean a second three-variant enum with its own names. `Command::Mem`
   carries an `EngineKind`.
2. **07 edits `src/lib.rs` and `src/main.rs`**, which plan 01 owns, as the roadmap now declares: the `Command`
   variants, `parse_command` arms, `USAGE`, the `pub mod measure;`/`pub mod gate;` lines, two `Error` variants and
   their tests in `lib.rs`; the `bench`, `mem`, `gate` and `fingerprint` printers in `main.rs`. These lines are the
   CLI of `measure`; no other wave-2 plan edits them.
3. **The `jetty-vt` adapter** is plan 01's `engine::jetty::JettyVt::new(cols, rows, scrollback)`, built like
   `Alacritty::new` and `Rio::new`; `measure` builds every engine in one private function from an `EngineKind`, and
   reuses `conformance`'s constructor if one exists.
4. **Design §6.3's criterion benches live in `tools/vt-diff/benches/feed.rs`**, not inside `jetty-vt`: the Plan B
   payloads are in `vt-diff`, and a `jetty-vt` dev-dependency on `vt-diff` would be a cycle (two copies of
   `jetty-vt`'s types). The §6.3 bench for search over a full scrollback needs plan 06's `search` and is not in this
   plan (Closing item).
5. **Design §7's end-to-end bullet** (`scripts/bench-ab.sh` through the real server does not read "slower") cannot
   run here: the server runs rio-vt until the switch, and 07 touches no product crate. It belongs to plan 08, the
   first change in which the server runs `jetty-vt`.

## Inventory rows

Plan 07 owns no inventory row (roadmap: "None (speed and memory, design §7)"). The speed and memory constraints it
measures sit in the inventory's "Design constraints, not v1 work" list, which has no Key cells; the related rows
(`Ground fast path`, 01; `Scrollback storage`, 04) belong to their plans, whose cases guard any fix here.

## File map

| File | Task | Responsibility |
|---|---|---|
| `tools/vt-diff/src/measure.rs` | 1, 2, 4 | `Feeder`, payloads, `bench`, `mem`, mem lines, `Samples`, `Verdict`, `AbRow`, `bench_ab`, fingerprints |
| `tools/vt-diff/src/gate.rs` | 3 | `Machine`, `Build`, `GateInput`, `GateVerdict`, `decide`, `report` |
| `tools/vt-diff/src/lib.rs` | 1, 3, 4 | `Command`, `parse_command`, `USAGE`, module lines, `Error` variants |
| `tools/vt-diff/src/main.rs` | 1, 3, 4 | printers; `gate` orchestration (child processes, exit code) |
| `tools/vt-diff/benches/feed.rs`, `tools/vt-diff/Cargo.toml` | 4 | criterion feed bench |
| `docs/engineering/jetty-vt.md` | 6 (8) | "Measuring speed and memory" section |
| this plan | 7, Closing | Results, Rulings for review, Deviations from this plan |
| `crates/jetty-vt/src/**` | 8 | measured fixes only |

---

### Task 1: Pre-flight, the `Feeder`, and the `jetty-vt` arms of `bench` and `mem`

**Files:** modify `tools/vt-diff/src/measure.rs`, `src/lib.rs`, `src/main.rs`.

**Interfaces:**
- Consumes: `engine::Engine` (`feed`, `snap`), the three adapters, `conformance::EngineKind::{ALL, name}`,
  `corpus::bench_payloads(cols, rows)`, `vt_diff::SCROLLBACK`, `Error::{ReadRss, NoRss}` (plan 01, as landed).
- Produces (`measure.rs`; `lib.rs` declares `pub mod measure;`):

```rust
pub const GRID: (usize, usize) = (103, 28);
pub const MEM_LINES: u32 = 200_000;
#[must_use] pub fn payloads() -> Vec<(&'static str, Vec<u8>)>;     // corpus::bench_payloads(GRID.0, GRID.1)
pub struct Feeder { /* kind: EngineKind, engine: Box<dyn Engine> */ }   // a manual Debug naming the kind
impl Feeder {
    #[must_use] pub fn new(kind: EngineKind) -> Self;              // GRID, SCROLLBACK
    pub fn feed(&mut self, bytes: &[u8]);
}
pub struct BenchRow { pub name: &'static str, pub alacritty: f64, pub rio: f64, pub jetty_vt: f64 }   // MiB/s
#[must_use] pub fn bench() -> Vec<BenchRow>;                       // best of seven rounds, as today, three engines
pub struct MemReport { pub before: u64, pub after: u64 }           // KiB, unchanged
impl MemReport { #[must_use] pub fn engine_kib(&self) -> u64 }     // after.saturating_sub(before)
pub fn mem(kind: EngineKind) -> Result<MemReport, Error>;          // MEM_LINES into a fresh Feeder
#[must_use] pub fn format_mem_line(kind: EngineKind, report: &MemReport) -> String;
#[must_use] pub fn parse_mem_line(line: &str) -> Option<(EngineKind, u64)>;   // (kind, engine KiB)
```

`lib.rs`: `Which` is deleted; `Command::Mem(EngineKind)`; `"mem"` accepts `alacritty`, `rio` and `jetty-vt` (match
on `EngineKind::ALL` by `name()`; `BadArgument { name: "engine", expected: "alacritty, rio or jetty-vt" }`); `USAGE`
reads `... | bench | mem <alacritty|rio|jetty-vt> | ...`. The line format is today's: `"{name}: rss before {before}
KiB, after {after} KiB, engine ~{engine_kib} KiB"`.

- [ ] **Step 1: Pre-flight.** In the worktree:
  `grep -c 'plan 02\|plan 04' tools/vt-diff/corpus/known-failures.toml` → `0` (02 and 04 have landed and cleared
  their hand-offs); `cargo run -p vt-diff -- conformance | tail -1` → a summary line with `passing on jetty-vt`;
  `grep -n 'pub fn bench\|pub fn mem\|fn rss_kib\|pub enum Which' tools/vt-diff/src/measure.rs` → all four found;
  `grep -n 'pub const ALL\|fn name' tools/vt-diff/src/conformance/mod.rs` → both found for `EngineKind`. Read
  `src/engine/{mod,rio,alacritty,jetty}.rs` and note each adapter's constructor. **Stop and report** if any check
  fails (a missing dependency or a renamed interface); do not adapt 01's modules.
- [ ] **Step 2: Write the failing tests** (in `measure.rs`'s test module; `lib.rs` tests extended)

```rust
#[test] fn feeder_builds_every_engine() {
    // for kind in EngineKind::ALL: Feeder::new(kind).feed(b"ab\r\n") does not panic
}
#[test] fn payloads_are_the_five_plan_b_payloads() {
    // names == ["scrolling", "scrolling_fullscreen", "dense_cells", "text", "unicode"]; each len >= 1 << 20
}
#[test] fn mem_line_round_trips() {
    // for kind in ALL: parse_mem_line(&format_mem_line(kind, &MemReport { before: 100, after: 8_800 }))
    //   == Some((kind, 8_700)); format_mem_line(Rio, ..) == "rio: rss before 100 KiB, after 8800 KiB, engine ~8700 KiB"
}
#[test] fn mem_line_parse_rejects_other_text() {
    // None for "", "rio: rss before 1 KiB", "vim: rss before 1 KiB, after 2 KiB, engine ~1 KiB",
    // "rio: rss before 1 KiB, after 2 KiB, engine ~x KiB"
}
// lib.rs good_command_lines_parse: "mem jetty-vt" -> Command::Mem(EngineKind::JettyVt); "mem rio" -> Mem(Rio)
// lib.rs bad_command_lines_are_errors: add "mem jetty", "mem jetty-vt x"
```

- [ ] **Step 3: Run and see them fail.** `cargo test -p vt-diff measure` and `cargo test -p vt-diff --lib tests` →
  compile errors (`Feeder`, `format_mem_line` not defined).
- [ ] **Step 4: Implement.** `Feeder::new` matches on the kind and boxes the adapter with `GRID` and `SCROLLBACK`
  (the only place that names adapter constructors; reuse a `conformance` constructor if one exists). `bench` and
  `mem` go through `Feeder`; `mem` builds the payload before reading the first RSS, as today, and keeps the feeder
  alive (`std::hint::black_box`) until the second read. `main.rs`: `bench` prints a fourth column `jetty-vt MiB/s`
  and `jetty-vt/rio` instead of `rio/alacritty`; `mem` prints `format_mem_line`.
- [ ] **Step 5: Run and see them pass.** `cargo test -p vt-diff` → every test passes (name the count). Then
  `cargo run --release -p vt-diff -- mem jetty-vt` → one line starting `jetty-vt: rss before`.
- [ ] **Step 6: Gate and commit:** `feat(vt-diff): jetty-vt arms for bench and mem` (stage
  `tools/vt-diff/src/measure.rs tools/vt-diff/src/lib.rs tools/vt-diff/src/main.rs`).

### Task 2: Samples, the bench-ab verdict and the in-process A/B

**Files:** modify `tools/vt-diff/src/measure.rs`.

**Interfaces:**
- Consumes: `Feeder`, `payloads()` (Task 1).
- Produces:

```rust
pub const SLOWER_RATIO: f64 = 1.10;
pub const FASTER_RATIO: f64 = 0.90;
pub const FEEDS_PER_SAMPLE: usize = 8;
pub struct Samples { /* secs: Vec<f64>, non-empty, finite, >= 0, sorted ascending */ }
impl Samples {
    #[must_use] pub fn new(secs: Vec<f64>) -> Option<Self>;   // None: empty, or any value negative or not finite
    pub fn median(&self) -> f64;                               // even count: mean of the two middle values
    pub fn min(&self) -> f64;
    pub fn max(&self) -> f64;
    pub fn count(&self) -> usize;
}
pub enum Verdict { Slower, Faster, NoChange }                  // Display: "slower", "faster", "no measurable change"
#[must_use] pub fn verdict(a: &Samples, b: &Samples) -> Verdict;
pub struct AbRow { pub payload: &'static str, pub a: Samples, pub b: Samples }
impl AbRow { #[must_use] pub fn ratio(&self) -> f64 /*b.median / a.median*/; #[must_use] pub fn verdict(&self) -> Verdict }
#[must_use] pub fn bench_ab(a: EngineKind, b: EngineKind, rounds: NonZeroUsize) -> Vec<AbRow>;   // every payload
fn bench_ab_on(payloads: &[(&'static str, Vec<u8>)], a: EngineKind, b: EngineKind, rounds: NonZeroUsize,
               feeds_per_sample: usize) -> Vec<AbRow>;
```

`verdict`: `Slower` iff `b.median / a.median > SLOWER_RATIO && b.min > a.max`; `Faster` iff `ratio < FASTER_RATIO &&
b.max < a.min`; else `NoChange` (strict comparisons, as `bench-ab.sh`). `bench_ab_on`, per payload: two fresh
`Feeder`s (two instances even when `a == b`), one warm-up feed each, then `rounds` rounds; a round times
`feeds_per_sample` feeds with `Instant` for each side, A first on odd rounds (1-based), B first on even ones.
`Samples::new` on the collected durations cannot fail (rounds ≥ 1, durations finite): the documented-invariant
`expect`.

- [ ] **Step 1: Write the failing tests**

```rust
fn s(v: &[f64]) -> Samples { Samples::new(v.to_vec()).unwrap() }
fn n(r: usize) -> NonZeroUsize { NonZeroUsize::new(r).unwrap() }
#[test] fn samples_reject_empty_and_non_finite() { /* new(vec![]), [1.0, NaN], [INFINITY], [-1.0] -> None */ }
#[test] fn median_min_max() { /* [3.0, 1.0, 2.0]: 2.0, 1.0, 3.0; [4.0, 1.0, 3.0, 2.0]: median 2.5, count 4 */ }
#[test] fn clearly_slower_is_slower() { /* a [1.0, 1.01, 1.02], b [1.20, 1.21, 1.22] -> Slower */ }
#[test] fn clearly_faster_is_faster() { /* a [1.20, 1.21, 1.22], b [1.0, 1.01, 1.02] -> Faster */ }
#[test] fn slower_needs_both_the_ratio_and_disjoint_ranges() {
    // a [1.0, 1.0, 2.0], b [1.3, 1.3, 1.3]: ratio 1.30 but b.min 1.3 < a.max 2.0 -> NoChange
    // a [1.0, 1.0, 1.0], b [1.05, 1.05, 1.05]: disjoint but ratio 1.05 -> NoChange
}
#[test] fn ratio_at_the_threshold_is_no_change() { /* a [1.0; 3], b [1.1; 3] (ratio == 1.10) -> NoChange;
                                                     a [1.0; 3], b [0.9; 3] -> NoChange */ }
#[test] fn verdict_names() { /* to_string: "slower", "faster", "no measurable change" */ }
#[test] fn bench_ab_measures_every_payload_and_round() {
    // bench_ab_on(&[("x", b"ab\r\n".repeat(64)), ("y", b"y\r\n".repeat(64))], Rio, JettyVt, n(3), 1), and the
    // same with Rio, Rio (the A/A shape):
    // 2 rows, payloads ["x", "y"], each a.count() == 3 and b.count() == 3, every value >= 0
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p vt-diff measure` → compile errors (`Samples` not defined).
- [ ] **Step 3: Implement** the items above; `bench_ab` calls `bench_ab_on(&payloads(), a, b, rounds,
  FEEDS_PER_SAMPLE)`.
- [ ] **Step 4: Run and see them pass.** `cargo test -p vt-diff measure` → the new 8 pass with Task 1's (name the
  count).
- [ ] **Step 5: Gate and commit:** `feat(vt-diff): interleaved engine A/B with the bench-ab verdict rule` (stage
  `tools/vt-diff/src/measure.rs`).

### Task 3: The gate: machine state, decision, report and `vt-diff gate`

**Files:** create `tools/vt-diff/src/gate.rs`; modify `src/lib.rs`, `src/main.rs`.

**Interfaces:**
- Consumes: `AbRow`, `Verdict`, `bench_ab`, `parse_mem_line` (Tasks 1-2).
- Produces (`gate.rs`, declared `pub mod gate;`):

```rust
pub const MAX_LOAD: f64 = 1.0;
pub const GOVERNOR: &str = "performance";
pub const DEFAULT_ROUNDS: usize = 5;
pub const MIN_ROUNDS: usize = 3;
pub const MEM_RUNS: usize = 5;
pub const MEM_BUDGET_BYTES: u64 = 34_720_000;
pub struct Machine { pub governor: String, pub load: [f64; 3] }
impl Machine {
    pub fn read() -> Result<Self, Error>;   // /proc/loadavg; /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor,
                                            // trimmed; a missing governor file reads as "n/a"
    pub fn parse(loadavg: &str, governor: Option<&str>) -> Result<Self, Error>;   // the first three fields
    pub fn quiet(&self) -> Result<(), String>;
}
pub enum Build { Release, Debug }           // main: if cfg!(debug_assertions) { Debug } else { Release }
pub struct GateInput { pub build: Build, pub before: Machine, pub after: Machine, pub aa: Vec<AbRow>,
                       pub ab: Vec<AbRow>, pub rio_kib: Vec<u64>, pub jetty_kib: Vec<u64> }
pub enum GateVerdict { Pass, Fail(Vec<String>), NotMeasured(Vec<String>) }
impl GateVerdict { #[must_use] pub fn exit_code(&self) -> u8 }   // Pass 0, NotMeasured 2, Fail 3
                                                                 // (1 stays "the command failed", anyhow's)
// Display: "PASS", "FAIL (r1; r2)", "NOT MEASURED (r1; r2)"
#[must_use] pub fn median_kib(runs: &[u64]) -> Option<u64>;      // None if empty; even count: lower middle
#[must_use] pub fn decide(input: &GateInput) -> GateVerdict;
#[must_use] pub fn report(input: &GateInput, verdict: &GateVerdict) -> String;
```

`lib.rs`: `Error::ReadLoadAvg(#[source] std::io::Error)` ("cannot read /proc/loadavg") and `Error::LoadAvg(String)`
("cannot parse /proc/loadavg: {0:?}"); `Command::Gate { rounds: NonZeroUsize }`; `gate` with no argument is
`DEFAULT_ROUNDS`, `gate N` needs `N >= MIN_ROUNDS` (`BadArgument { name: "ROUNDS", expected: "an integer of at
least 3" }`); `USAGE` gains `| gate [ROUNDS]`.

Exact reason texts (tests match them):
- `quiet`: `governor is {g}, not performance`; `load average {l:.2} is not under 1.00` (governor first, both if both).
- `decide`, not measured: a `Debug` build gives exactly `["debug build (run with --release)"]`; otherwise, in this
  order: `before the run: {quiet reason}`;
  `after the run: {quiet reason}`; `A/A rio vs rio reads {verdict} on {payload}`; `no memory runs` (either list
  empty).
- `decide`, failures (only when nothing above applies): `jetty-vt is slower than rio on {payload} (B/A {ratio:.2})`;
  `jetty-vt memory {j} KiB is above rio's {r} KiB` (medians); `jetty-vt memory {j} KiB is above the budget of
  34,720,000 bytes` (`j * 1024 > MEM_BUDGET_BYTES`).

`report`: lines `build: release|debug, rounds {n}, {FEEDS_PER_SAMPLE} feeds per sample`;
`machine before: governor {g}, load {l1:.2} {l5:.2} {l15:.2}`; the same for `after`; an `A/A rio vs rio (noise
floor)` table and an `A/B rio vs jetty-vt` table, one line per payload: payload, A median/min/max and B
median/min/max in ms to 3 decimals, `B/A` to 2 decimals, verdict; `memory, engine KiB ({MEM_RUNS} runs each)` with
the rio and jetty-vt runs and medians and the budget; and last `vt-diff gate: {verdict}`.

`main.rs` `gate(rounds)`: `Machine::read()`; in a debug build skip every measurement (empty lists) and go straight to
`decide`; otherwise `bench_ab(Rio, Rio, rounds)`; `bench_ab(Rio, JettyVt, rounds)`; then
`MEM_RUNS` times, alternating which engine goes first (rio first on even runs), spawn
`std::env::current_exe()` with `["mem", kind.name()]`, require exit success, and `parse_mem_line` its single stdout
line (anything else: `anyhow` error quoting the output); `Machine::read()` again; `decide`; print `report`; return
`ExitCode::from(verdict.exit_code())`. `main` becomes `fn main() -> anyhow::Result<ExitCode>` (other commands
return `ExitCode::SUCCESS`).

- [ ] **Step 1: Write the failing tests** (`gate.rs` test module; helpers build `AbRow`s from literal samples)

```rust
fn quiet() -> Machine { Machine { governor: "performance".into(), load: [0.2, 0.2, 0.2] } }
fn same(p: &'static str) -> AbRow   /* a, b [1.0, 1.0, 1.0] */;
fn slow(p: &'static str) -> AbRow   /* a [1.0, 1.0, 1.0], b [1.5, 1.5, 1.5] */;
fn input() -> GateInput /* Release, quiet before and after, aa and ab = same() for the 5 payload names,
                           rio_kib [8700; 5], jetty_kib [8000; 5] */;
#[test] fn parses_loadavg() { /* parse("0.52 0.37 0.31 1/900 12345\n", Some("performance\n")):
                                 load [0.52, 0.37, 0.31], governor "performance" */ }
#[test] fn malformed_loadavg_is_an_error() { /* "", "abc 1 2", "0.5 0.4" -> Err(Error::LoadAvg(_)) */ }
#[test] fn missing_governor_is_not_quiet() { /* parse("0.1 0.1 0.1 1/1 1", None): governor "n/a";
                                               quiet() == Err("governor is n/a, not performance") */ }
#[test] fn quiet_needs_load_under_one() { /* load 0.99 Ok; 1.00 Err("load average 1.00 is not under 1.00") */ }
#[test] fn a_clean_run_passes() { /* decide(&input()) == Pass; exit_code 0 */ }
#[test] fn debug_build_is_not_measured() { /* build Debug -> NotMeasured(["debug build (run with --release)"]) */ }
#[test] fn load_after_the_run_counts() { /* after.load[0] = 1.5 ->
                                           NotMeasured(["after the run: load average 1.50 is not under 1.00"]) */ }
#[test] fn noisy_aa_on_any_payload_is_not_measured() { /* aa[2] = slow("dense_cells") ->
                                           NotMeasured(["A/A rio vs rio reads slower on dense_cells"]) */ }
#[test] fn slower_on_one_payload_fails() { /* ab[0] = slow("scrolling") ->
                                           Fail(["jetty-vt is slower than rio on scrolling (B/A 1.50)"]); exit 3 */ }
#[test] fn memory_above_rio_fails_and_equal_passes() { /* jetty [8701; 5] -> Fail(["jetty-vt memory 8701 KiB is
                                           above rio's 8700 KiB"]); jetty [8700; 5] -> Pass */ }
#[test] fn memory_above_the_budget_fails() { /* rio [40000; 5], jetty [33907; 5] -> Fail(["jetty-vt memory 33907 KiB
                                           is above the budget of 34,720,000 bytes"]); jetty [33906; 5] -> Pass */ }
#[test] fn not_measured_wins_over_fail() { /* governor "powersave" before, ab[0] slow -> NotMeasured([
                                           "before the run: governor is powersave, not performance"]); exit 2 */ }
#[test] fn median_kib_of_runs() { /* [] None; [5, 1, 3] Some(3); [4, 1, 3, 2] Some(2) */ }
#[test] fn report_ends_with_the_verdict() { /* report(&input(), &Pass) last line "vt-diff gate: PASS"; it contains
                                           "A/A rio vs rio (noise floor)", "A/B rio vs jetty-vt", "memory, engine KiB";
                                           NotMeasured(["a", "b"]) displays "NOT MEASURED (a; b)" */ }
// lib.rs: "gate" -> Gate { rounds: 5 }; "gate 7" -> Gate { rounds: 7 }; bad: "gate 2", "gate x", "gate 5 6"
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p vt-diff gate` → compile errors (`gate` module missing).
- [ ] **Step 3: Implement** `gate.rs`, the `lib.rs` lines and `main.rs`'s `gate`.
- [ ] **Step 4: Run and see them pass.** `cargo test -p vt-diff` → every test passes (name the count). Then
  `cargo run -p vt-diff -- gate; echo "exit $?"` (a debug build) → the report ends with
  `vt-diff gate: NOT MEASURED (debug build (run with --release))` and `exit 2`: the debug guard works end to end.
- [ ] **Step 5: Gate and commit:** `feat(vt-diff): speed and memory gate with a noise floor and quiet-machine check`
  (stage `tools/vt-diff/src/gate.rs tools/vt-diff/src/lib.rs tools/vt-diff/src/main.rs`).

### Task 4: Fix-measurement tools: fingerprints and the criterion feed bench

**Files:** modify `tools/vt-diff/src/measure.rs`, `src/lib.rs`, `src/main.rs`, `tools/vt-diff/Cargo.toml`
(`[dev-dependencies] criterion.workspace = true`; `[[bench]] name = "feed"`, `harness = false`); create
`tools/vt-diff/benches/feed.rs`.

**Interfaces:**
- Consumes: `Feeder`, `payloads()`; `Engine::snap` (the `Snap` derives `Debug`).
- Produces:

```rust
impl Feeder { #[must_use] pub fn fingerprint(&self) -> u64 }   // FNV-1a 64 over `{:?}` of snap(), streamed
#[must_use] pub fn fingerprints(kind: EngineKind) -> Vec<(&'static str, u64)>;   // each payload, fresh Feeder, fed once
struct Fnv1a(u64);   // impl fmt::Write; offset 0xcbf2_9ce4_8422_2325, prime 0x0100_0000_01b3
```

`lib.rs`: `Command::Fingerprint(EngineKind)`, `fingerprint <engine>`; `USAGE` gains `| fingerprint <engine>`.
`main.rs` prints one line per payload: `{payload} {hash:016x}`. The hash streams through `fmt::Write` (`write!(fnv,
"{snap:?}")`), so the ~10,000-row snapshot is never one string.

`benches/feed.rs` (`#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]`, as `jetty-term`'s bench):
one `BenchmarkGroup` per payload named `feed/{payload}`, `Throughput::Bytes(len)`, functions `rio` and `jetty-vt`;
each warms its `Feeder` with one feed outside the timed region, then `b.iter(|| feeder.feed(black_box(&payload)))`.
Ids are compared across fixes; do not rename them.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn fnv1a_matches_the_reference_vectors() {
    // "" 0xcbf29ce484222325, "a" 0xaf63dc4c8601ec8c, "foobar" 0x85944171f73967e8 (written through fmt::Write,
    // "foobar" also as "foo" then "bar")
}
#[test] fn fingerprint_changes_with_the_screen_and_repeats_without() {
    // two Feeders of JettyVt fed b"ab": equal; a third fed b"ac": different
}
// lib.rs: "fingerprint jetty-vt" -> Fingerprint(JettyVt); bad: "fingerprint", "fingerprint vim"
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p vt-diff measure` → compile errors (`fingerprint` not
  defined).
- [ ] **Step 3: Implement** the items, the command and the bench.
- [ ] **Step 4: Run and see them pass.** `cargo test -p vt-diff` → every test passes (name the count);
  `cargo test -p vt-diff --benches` → the bench builds and runs each benchmark once without measuring;
  `cargo run --release -p vt-diff -- fingerprint jetty-vt` → five lines, `scrolling ` … `unicode `, each with 16 hex
  digits; run it twice, outputs identical.
- [ ] **Step 5: Gate and commit:** `feat(vt-diff): engine fingerprints and a criterion feed bench for measuring
  fixes` (stage `Cargo.lock tools/vt-diff/Cargo.toml tools/vt-diff/benches/feed.rs tools/vt-diff/src/measure.rs
  tools/vt-diff/src/lib.rs tools/vt-diff/src/main.rs`).

### Task 5: Conformance cases and ratchets (no rows owned)

**Files:** none changed unless a check below fails.

Plan 07 owns no inventory row (§ Inventory rows), so it writes no conformance case and makes no ruling under design
§6.1. This task proves the ratchets are untouched by Tasks 1-4.

- [ ] **Step 1: Confirm the ownership.** `grep -n '^| 07 | None' docs/superpowers/plans/2026-12-08-jetty-vt-roadmap.md`
  → one line, the Ownership row `| 07 | None (speed and memory, design §7). | …`. If it prints nothing, stop and report.
- [ ] **Step 2: Known failures unchanged.** `cargo test -p vt-diff --test conformance failures_match_known_failures`
  → `test result: ok. 1 passed`; `git diff --exit-code plan/vt-plans -- tools/vt-diff/corpus` → exit 0 (no corpus,
  `known-failures.toml` or `uncovered.txt` change).
- [ ] **Step 3: Coverage ratchet current.** `cargo run -p vt-diff -- uncovered | diff - tools/vt-diff/corpus/uncovered.txt`
  → no output. No commit for this task. (Task 8 repeats Steps 2-3 after every fix: a fix never edits a case or a
  known failure; if a fix makes a recorded `jetty-vt` failure pass, it deletes that entry in the same commit.)

### Task 6: Architecture doc: measuring speed and memory

**Files:** modify `docs/engineering/jetty-vt.md` (plan 01 created it, under 6 KB; this adds about 1.5 KB).

- [ ] **Step 1: Write the section** `## Measuring speed and memory`, saying (prose, no code): what design §7 gates
  and against which baseline (rio-vt from the fork, grapheme clustering off as in `jetty-term`); why speed is an
  in-process interleaved A/B with rio as the reference (drift and cache effects hit both sides; ratios stay
  comparable across fixes); the A/A noise floor and the quiet rule (governor `performance`, load under 1.00 before
  and after), and that NOT MEASURED is not a verdict; why memory runs in child processes (RSS does not shrink after
  a drop) and compares medians of five; the commands (`cargo run --release -p vt-diff -- gate`, `bench`,
  `mem <engine>`, `fingerprint <engine>`, `cargo bench -p vt-diff --bench feed`); how a fix is measured (criterion
  baseline, unchanged fingerprints, gate re-run); that the end-to-end `bench-ab.sh` check is plan 08's. Link this
  plan for the thresholds instead of copying them.
- [ ] **Step 2: Check the size.** `wc -c docs/engineering/jetty-vt.md` → under 8,192 bytes. Commit
  `docs(jetty-vt): how speed and memory are measured and gated` (stage `docs/engineering/jetty-vt.md`).

### Task 7: Run the gate and record the result

**Files:** modify this plan (append `## Results`).

- [ ] **Step 1: Check the baseline is rio-vt as Jetty builds it.** `cargo tree -i rio-vt -e normal --depth 1` → one
  root line `rio-vt v0.5.32 (https://github.com/ben-page/rio?rev=b054f409286011e5775baf2f0970e4c6bf4d99e5#b054f409)`
  (or the same URL and rev in cargo's form) with both `jetty-term` and `vt-diff` under it; and
  `grep -n 'set_grapheme_clustering(false)' crates/jetty-term/src/term.rs tools/vt-diff/src/engine/rio.rs` → one hit
  in each. If either differs, stop and report: the baseline is not Jetty's.
- [ ] **Step 2: Build.** `cargo build --release -p vt-diff` → `Finished`.
- [ ] **Step 3: Check the machine.** `cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor /proc/loadavg`.
  If the governor is not `performance`, waiting cannot help: go to Step 4 now (the gate will say NOT MEASURED). If
  it is and the 1-minute load is 1.00 or more, wait up to 10 minutes for it to fall (with the harness's wait tool,
  not a foreground `sleep`), then go on either way.
- [ ] **Step 4: Run the gate.** `target/release/vt-diff gate > target/vt-gate-1.txt; echo "exit $?"; cat
  target/vt-gate-1.txt` → the report, last line `vt-diff gate: PASS`, `… FAIL (…)` or `… NOT MEASURED (…)`, and the
  exit code 0, 3 or 2 matching it.
- [ ] **Step 5: Record.** Append `## Results` to this plan: the date, `uname -r`, the CPU model
  (`awk -F': ' '/model name/ { print $2; exit }' /proc/cpuinfo`), the whole report verbatim in a fenced block, and
  one line: "Gate: PASS", "Gate: FAIL (reasons)" or "Gate: NOT MEASURED (reasons); the numbers above are not
  gate-grade". Also run `target/release/vt-diff bench` and record its table (informational, best of seven, with
  alacritty). Commit `docs(plans): jetty-vt 07 gate results` (stage this plan).
- [ ] **Step 6: Branch.** PASS → skip Task 8, go to Closing. NOT MEASURED → skip Task 8 (fixes need gate-grade
  numbers), go to Closing; the owner re-runs `cargo run --release -p vt-diff -- gate` on a quiet machine. FAIL →
  Task 8.

### Task 8: Measured fixes (only after a gate-grade FAIL)

**Files:** the `crates/jetty-vt/src/` modules the profile names; `docs/engineering/jetty-vt.md` when a fix changes a
data structure or algorithm the doc describes; this plan's Results.

Rules for every fix: the machine is quiet for every measurement (Task 7 Step 3; if it stops being quiet, stop the
task and record NOT MEASURED); no change to § Interfaces for later plans in plan 01, to the routing tables or to
any case or expected value; no product crate; the owning plan's unit tests stay green unchanged; no
`unsafe` (the crate forbids it), no new dependency. At most three fix iterations; if the gate still fails after the
third, stop and report with the profiles.

- [ ] **Step 1: Pick the target.** The FAIL reasons name the payloads (speed) or memory. For speed, profile the
  worst payload: `perf record -F 2999 -g -o target/perf-07.data -- cargo bench -p vt-diff --bench feed --
  --profile-time 10 'feed/<payload>/jetty-vt'`, then `perf report -i target/perf-07.data --no-children --sort sym
  | head -40`. If `perf` is unavailable (`perf_event_paranoid` above 2), read the hot path named by the payload
  (`ops/print`, `grid` scroll and history, `ops/sgr` and `Styles::intern` for `dense_cells`). For memory, compare
  `std::mem::size_of` of `Row`, `Cell` and the history ring's per-row overhead against 103 cells × 8 bytes. Write
  the hypothesis in one sentence in the Results.
- [ ] **Step 2: Record the before.** `cargo bench -p vt-diff --bench feed -- --save-baseline before-N
  'feed/<payload>/jetty-vt'` (N = iteration) and `target/release/vt-diff fingerprint jetty-vt >
  target/fp-before.txt` (memory: five `target/release/vt-diff mem jetty-vt` runs, median).
- [ ] **Step 3: Pin the behavior the fix touches.** If no existing unit test in the owning module covers the code
  path being changed (for example the bulk print path across a wide pair, or history recycling at the cap), add one
  that passes before the change and name it. Run `cargo test -p jetty-vt` → every test passes (name the count).
- [ ] **Step 4: Make the change** in the owning module, keeping its structure rules (plan 01 Global Constraints:
  layers, `pub(crate)`, files under ~400 lines).
- [ ] **Step 5: Measure the after.** `cargo bench -p vt-diff --bench feed -- --baseline before-N
  'feed/<payload>/jetty-vt'` → the `change:` line and `Performance has improved.` (memory: the five-run median is
  lower). `cargo build --release -p vt-diff && target/release/vt-diff fingerprint jetty-vt | diff
  target/fp-before.txt -` → no output. A change that does not improve, or changes a fingerprint, is reverted
  (`git checkout -- <paths>`) and the next hypothesis tried (it counts as an iteration).
- [ ] **Step 6: Re-run the ratchets and the gate.** Task 5 Steps 2-3; `scripts/check.sh` (Passed: N, Failed: 0);
  `target/release/vt-diff gate > target/vt-gate-N.txt; echo "exit $?"`.
- [ ] **Step 7: Commit** `perf(jetty-vt): <what changed> (<payload> B/A <before> -> <after>)`, body: the criterion
  `change:` line, the gate's A/B line for the payload before and after, the load average, and "fingerprints
  unchanged" (stage the changed `crates/jetty-vt` paths, and `docs/engineering/jetty-vt.md` if a described structure
  changed). Append the iteration's numbers to Results. Repeat from Step 1 while the gate reads FAIL.

### Closing

- [ ] Append `## Rulings for review` to this plan. No conformance case means no §6.1 expected-value ruling; the
  owner reviews these gate decisions, each with its source:
  1. Quiet = governor `performance` and 1-minute load `< 1.00`, before and after (source: `scripts/bench-common.sh`
     `preflight`, "The CPU governor must be `performance` and the 1-minute load average under MAX_LOAD (default
     1.0)").
  2. Speed is measured in process (rio and `jetty-vt` in one binary, interleaved), not by building two binaries as
     `bench-ab.sh` does; the verdict rule and the A/A requirement are `bench-ab.sh`'s, verbatim (design §7).
  3. One sample = 8 feeds of a ~1 MiB payload; 5 rounds by default (`bench-ab.sh`'s `ROUNDS`).
  4. Memory compares medians of 5 child-process runs, `jetty-vt` ≤ rio (design §7: "uses no more than the
     baseline"); a tie passes. The budget check uses the engine's RSS growth against 34,720,000 bytes, the server
     budget, which is looser than an engine-only reading (24,720,000); with rio at about 8.7 MB, the rio comparison
     is the binding check either way.
  5. NOT MEASURED exits 2 and FAIL exits 3, so a script can tell them apart from a tool error (1).
  6. `Which` replaced by `EngineKind`; 07's edits to `lib.rs` and `main.rs` (§ Deviations from plan 01's
     interfaces).
  7. Open for the owner (not filed: only the owner posts issues): the design §6.3 criterion bench for search over a
     full scrollback (needs plan 06); the end-to-end `bench-ab.sh` check (plan 08); the inventory's "at least 80% of
     alacritty's throughput" is printed by `vt-diff bench` but not gated, since design §7 gates against rio only.
- [ ] Append `## Deviations from this plan` (what the executor changed and why), or "None".
- [ ] Report: commits (sha and subject), test counts ("Passed: N, Failed: 0"), the gate verdict with its last line
  and load averages, any fixes with their before/after numbers, and the rulings above. The branch is on
  `plan/vt-07`, not landed.
