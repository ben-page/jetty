# V1 Plan B — Performance Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The v1 slice passes every performance gate of the slice design §7 (vtebench, `cat`, idle CPU, memory, latency), led by profiles, and the Plan A performance follow-ups (#27) are each fixed or decided on evidence.

**Architecture:** No new crates and no wire change. A pre-flight (Task 0) checks the base. Measurement comes first: a headless profile (Task 1), criterion baselines (Task 2), windowed gate tooling and a `jetty` latency preset (Task 3), and one owner-present baseline session (Task 4). Then the server-core gap (Task 5, evidence-led, with a stop rule at ADR-0011), the #27 hygiene items (Tasks 6–10), and one owner-present closing gate (Task 12).

**Tech Stack:** Rust 1.100 (edition 2024); alacritty_terminal 0.26, crossbeam-channel 0.5, parking_lot 0.12, postcard 1, eframe/egui-wgpu 0.38; criterion 0.8 (dev); `perf` 7.3 (flat profiles at `perf_event_paranoid=2`); vtebench, hyperfine and Alacritty 0.17.0 from `spike/target/bench` (git-ignored, in the primary clone); `tools/jetty-drainbench`; `tools/jetty-latency-probe`.

**Spec:** `docs/superpowers/specs/2026-12-05-v1-slice-design.md` §7 (the gates). Inputs: Plan A `docs/superpowers/plans/2026-12-05-v1-plan-a-usable-slice.md` (Results, the R52 diagnosis, the `cat` waiver), `docs/superpowers/spike/2026-12-v0-results.md`, ADR-0009, ADR-0011, ADR-0012, ADR-0013, ADR-0014 (one client process per window, its memory numbers), issues #5, #27, #3, #4. Related input, not in scope: #38 (the tab bar allocates titles and widths every frame), #31 (Select All over the 64 MiB frame cap).

## Owner decisions — approved

The owner approved every recommendation in this plan on 2026-12-06 (one review of all five v1 plans). Treat each "decision to confirm with the owner" below as **decided to the recommendation**; Task 0/pre-flight still verifies the facts each one rests on, and a fact that turns out false reopens that decision (stop and ask).

Decided: the `cat` waiver closes on the spec §7 bar alone (≥ 0.80 of Alacritty). ADR-0011: record the thread changes in a **new ADR that supersedes it** (standards §4; no further amendment sections). Still stop-and-ask, because they depend on evidence this plan produces: a fix that needs a separate PTY read thread or a change inside `alacritty_terminal` (Task 5), a latency cause in egui/wgpu's present path, a memory excess inside alacritty's storage.

## Global Constraints

**Gates (spec §7, verbatim). All apply before this plan lands:**
- **vtebench** (all 12 cases, interleaved with Alacritty at the same grid, on a quiet machine with the `performance` governor): each case at ≥80% of Alacritty.
- **`cat` of 100 MB:** ≥80% of Alacritty.
- **Idle CPU:** about 0% for server plus client over 30 s.
- **Latency:** `scripts/perf-latency.sh` (from `plan/latency-probe`, once merged) shows the median within one frame of Alacritty's.
- **Memory:** the client is under 100 MB for one window with an idle shell. The server is under 10 MB base plus scrollback at about 24 B per cell. Default scrollback is **10,000 lines** (my call), configurable.
- **Profiling** with `perf` is part of the plan's performance task. Call-graph capture needs `kernel.perf_event_paranoid ≤ 1` (an owner `sysctl`, temporary).

**How the gates are read (this plan's decisions):**
- "≥80% of Alacritty" for a time is `time(Alacritty) / time(jetty) ≥ 0.80`, the reading Plan A used. Plan A's numbers: `scrolling` 0.71 (fails), `cat` 0.88; Task 4 re-measures on the current tree.
- vtebench samples are whole milliseconds. For a case whose Alacritty median is under 20 ms, the ratio uses the means of all samples (a 1 ms step there is over 5%); otherwise medians. Fixed before any measurement.
- The 12 cases are the directories of `spike/target/bench/vtebench/benchmarks`: `cursor_motion`, `dense_cells`, `light_cells`, `medium_cells`, `scrolling`, `scrolling_bottom_region`, `scrolling_bottom_small_region`, `scrolling_fullscreen`, `scrolling_top_region`, `scrolling_top_small_region`, `sync_medium_cells`, `unicode`. All terminals at 103x28 (`scripts/bench-common.sh`).
- Idle CPU "about 0%": ≤ 0.20% for server plus client over 30 s, the largest value Plan A accepted as about 0%.
- Memory, in bytes: client RSS < 100,000,000 (idle, one window); server RSS < 10,000,000 idle; server RSS after the 10,000-line scrollback is full at 103 columns < 10,000,000 + 10,000 × 103 × 24 = 34,720,000. ADR-0014 measured client RSS at 96,816 KiB for one window (release, X11, 960x600, an idle shell plus a hidden scratch terminal): a margin of about 0.9 MB.
- **For information, not gates:** idle CPU (server plus both clients) and each client's RSS with two windows, each with an idle shell and a hidden scratch terminal. Each window is its own client process (ADR-0014), so per-client idle costs add up per window.
- Latency: `LATENCY_TARGET=jetty REFRESH_HZ=<monitor Hz> scripts/perf-latency.sh` passes (Δp50 ≤ one frame; on the owner's 120 Hz panel, 8.33 ms). `scripts/perf-latency.sh` and `tools/jetty-latency-probe` are on `main`; the `jetty` preset is Task 3. The only measurement so far is the v0 spike (+3.2 ms).
- **Measurement conditions (folds in #4):** a quiet machine, the `performance` governor, interleaved runs, ≥3 rounds windowed and ≥5 rounds headless, the screen unlocked (`LockedHint=no` before and after). The windowed scripts enforce these in a preflight (Task 3). The v0 spike's own numbers are no longer a target (#4 closes when this plan's results are recorded).

**Architecture and code:**
- Standards in full (`docs/engineering/standards.md`), especially §1.4: no locks held across I/O, no per-cell or per-frame allocation on hot paths, PTY input written only by the writer thread. TDD, `scripts/check.sh` before every commit, Conventional Commits scoped by crate (`perf(jetty-server): …`).
- ADR-0011 stands: one reader/parser thread per terminal that parses each read under the emulator lock, no async runtime. **A separate PTY read thread (R52, rejected) is never adopted by this plan: if the evidence points there, the plan stops and the owner decides** (Task 5).
- **No wire change:** `PROTO_VERSION` stays as on `main` when this plan starts (Task 0 records it), and this plan changes no wire format; it does not edit `crates/jetty-protocol/tests/golden.rs`. A task that seems to need a wire change stops and asks the owner.
- A hot-path criterion bench (Task 2) that regresses by more than 10% needs a written justification in the commit (standards §3).
- Agents never start a windowed script on their own: `scripts/bench-slice.sh`, `scripts/bench-idle-mem.sh`, `scripts/perf-latency.sh` and `scripts/profile-windowed.sh` open windows on the owner's desktop. Headless tools (`jetty-drainbench`, `scripts/bench-headless.sh`, `scripts/profile-headless.sh`, `cargo bench`) are agent work.

**Profiling.** `kernel.perf_event_paranoid` is 2 on this machine. Checked on 2026-12-06: `perf record -e cycles:u` works; `--call-graph dwarf` and `--call-graph fp` (even with `-e cycles:u`) fail with "Failure to open any events". Flat profiles (`perf record -F 2999 -m 16 -p <pid>`, `perf report --stdio --sort comm,dso,sym`) and `perf stat -e cycles:u,instructions:u --per-thread` are the default. Call graphs need the owner: `sudo sysctl -w kernel.perf_event_paranoid=1`, and afterwards `sudo sysctl -w kernel.perf_event_paranoid=2`, then `cat /proc/sys/kernel/perf_event_paranoid` prints `2` (`sysctl -w` doesn't persist; a reboot also restores it).

**Owner-present sessions (two, plus one per failed closing gate):**
1. **Session 1, baseline (Task 4), about 25 minutes:** windowed gate run (12 cases + `cat`, with the spike), idle and memory (plus the two-window run, for information), latency against Jetty, windowed flat profiles of server and client (call graphs if the owner sets the sysctl).
2. **Session 2, closing gate (Task 12), about 20 minutes:** the same runs on the final code.
Each needs the owner at the machine, the screen unlocked, other work stopped (including other agent sessions' builds), and hands off the keyboard. A decision checkpoint (Task 5's stop rule) is a message to the owner, not a session.

**Base and parallel execution.**
- **Base:** this plan starts from a `main` that contains the fixes-and-hardening plan (`docs/superpowers/plans/2026-12-06-v1-fixes-and-hardening.md`): absolute selection lines (`LineTracker`, `SelectTextAbs`), bounded client queues, split oversized updates, panic isolation in `Router::guarded`, atlas re-passes, PTY reaping. Task 0 checks this, and re-verifies the symbols this plan cites from it.
- **In parallel with the shell-integration plan** (`docs/superpowers/plans/2026-12-06-v1-shell-integration-and-profiles.md`); both start together. Overlap files: `crates/jetty-server/src/{router.rs, router/commands.rs, lib.rs, client.rs, damage.rs}`, `crates/jetty-server/tests/common/mod.rs`, `apps/client/src/main.rs`, `tools/jetty-drainbench/src/main.rs`, `crates/jetty-term/src/{tests.rs, term.rs, osc.rs}`, `crates/jetty-protocol/src/lib.rs`, `crates/jetty-ui/src/conn.rs` (from its file table). It bumps `PROTO_VERSION` and adds an ADR.
- **Rules:** Tasks 1–4 are measurement and need no coordination. Before starting Task 5, rebase onto `main` (picking up whatever of the shell plan has landed), rebuild and re-run the gate (`scripts/check.sh`, name the counts); if the rebase changed any file under `crates/jetty-{term,pty,server,protocol,ui,render}`, re-run `scripts/bench-headless.sh` and the Task 2 benches and use those as the before numbers. Task 11 rebases again. Whichever of the two plans lands second rebases, carries the other's changes through (in particular a router terminal command it adds or changes, which Task 7 moves to the session thread) and re-runs the gate. This plan lands once, after Task 12. Never base work on another plan's unlanded branch.

**Files each task touches** (C = create, M = modify):

| Task | Files |
|---|---|
| 0 | M this plan (Rulings ledger) |
| 1 | M `tools/jetty-drainbench/src/main.rs`, M `scripts/bench-common.sh`, C `scripts/bench-headless.sh`, C `scripts/profile-headless.sh`, M this plan |
| 2 | M `Cargo.toml` (criterion features, verify), M `Cargo.lock`, M `crates/jetty-term/Cargo.toml`, C `crates/jetty-term/benches/pipeline.rs`, M `crates/jetty-ui/Cargo.toml`, C `crates/jetty-ui/benches/grid_apply.rs`, M `crates/jetty-render/Cargo.toml`, C `crates/jetty-render/benches/prepare.rs`, M this plan |
| 3 | M `scripts/bench-common.sh`, M `scripts/bench-slice.sh`, M `scripts/bench-idle-mem.sh`, C `scripts/profile-windowed.sh`, M `scripts/perf-latency.sh`, M `tools/jetty-latency-probe/src/target.rs`, M `tools/jetty-latency-probe/src/main.rs`, M `tools/jetty-latency-probe/Cargo.toml`, M `Cargo.lock`, M `apps/client/src/main.rs`, M `docs/engineering/standards.md` (§3 latency bullet) |
| 4 | M this plan |
| 5 | M `Cargo.toml` (`[profile.release]`, if C1 is kept); only if the profile selects them: M `crates/jetty-server/src/damage.rs`, M `crates/jetty-term/src/term.rs`, M `crates/jetty-term/src/osc.rs`, M `crates/jetty-term/src/lines.rs`; M this plan. Experiments live in a throwaway worktree, never landed |
| 6 | C `crates/jetty-server/src/persist.rs`, M `crates/jetty-server/src/lib.rs`, M `crates/jetty-server/src/router.rs`, M `crates/jetty-server/tests/common/mod.rs`, M `crates/jetty-server/tests/lifecycle.rs` |
| 7 | M `crates/jetty-server/src/router.rs`, M `crates/jetty-server/src/router/commands.rs`, M `crates/jetty-server/src/client.rs`, M `crates/jetty-server/src/session.rs`, M `crates/jetty-server/tests/common/mod.rs`, M `crates/jetty-server/tests/session.rs`, M `crates/jetty-server/tests/windows.rs`; M `crates/jetty-server/tests/isolation.rs` only if a comment's reasoning changes |
| 8 | M `crates/jetty-protocol/src/framing.rs`, M `crates/jetty-protocol/src/row.rs`, M `crates/jetty-protocol/src/lib.rs`, M `crates/jetty-term/src/encode.rs`, M `crates/jetty-term/src/tests.rs`, M `crates/jetty-server/src/session.rs`, M `crates/jetty-term/benches/pipeline.rs` |
| 9 | M `crates/jetty-ui/src/conn.rs` |
| 10 | M `crates/jetty-render/src/pipeline.rs`, M `crates/jetty-render/tests/gpu_smoke.rs`; only if the slot rule fires: M `crates/jetty-render/src/grid.rs`, M `crates/jetty-render/src/shader.wgsl`, M `crates/jetty-render/src/atlas.rs`, M `crates/jetty-render/src/boxdraw.rs` |
| 11 | none (rebase) |
| 12 | M this plan, M `docs/superpowers/plans/2026-12-05-v1-plan-a-usable-slice.md` (waiver line), C `docs/adr/NNNN-server-threading.md` (next free number; supersedes ADR-0011), M `docs/adr/0011-server-threading-no-async-runtime.md` (status line only), M `docs/adr/0002-egui-with-own-terminal-renderer.md` and `docs/adr/0009-spike-outcome-toolkit-and-transport.md` (status lines), M `docs/engineering/standards.md` (§3 bench list) |

## Review Focus

1. **The `jetty` latency preset must never reach the owner's daily Jetty server.** The owner runs Jetty daily; a preset that inherits `XDG_RUNTIME_DIR` would attach to that server and type `.` and Backspace into a real shell. The preset runs the client and server under a private `XDG_RUNTIME_DIR`/`XDG_STATE_HOME`/`XDG_CONFIG_HOME` → Task 3 test `jetty_env_is_private_and_wayland_absolute`.
2. **The server exits right after a tab closes.** Moving persistence to its own thread must not lose the last Recently closed write: the writer is joined before the server returns → Task 6 test `finish_writes_the_last_save`, plus the existing `close_tab_records_recently_closed_and_survives_restart`.
3. **A terminal command for a background tab (or a hidden scratch terminal), or for a terminal that exits while the command is queued.** Resize of a terminal that is not visible must still apply, and a command racing an exit must neither panic nor hang the session → Task 7 tests `resize_of_a_background_terminal_applies` and `command_after_terminal_exit_is_harmless`.
4. **Select All over a full scrollback while the program floods output.** It must complete, other clients' commands must not wait, and output must keep flowing afterwards → Task 7 test `select_all_under_flood_completes`.
5. **One huge message (a multi-MiB `SelectedText`) must not pin a session's frame buffer at that size** → Task 8 test `frame_buffer_shrinks_after_a_large_message`.
6. **A panic in a terminal command, now run on a session thread.** It must end that terminal, not the client's session or the server, and every client gets the notice → `tests/isolation.rs` `a_panicking_terminal_call_ends_that_terminal_not_the_server` and `a_panic_while_copying_still_answers_once`, kept passing by Task 7.
7. **A client floods terminal commands at a terminal whose lock is held.** Its queue stays within the budgets and the client is dropped like one that stops reading → Task 7 test `terminal_ops_count_against_the_queue_budget`.
8. **A command queued for a tab that then moves to another window** must neither panic nor reach the terminal after the move is refused for later commands → Task 7 test `terminal_op_after_tab_moved_is_harmless`.

---

### Task 0: Pre-flight

This plan cites the fixes-and-hardening plan's Tasks 1–14; its Tasks 15–20 were not executed when this plan was written. Check what landed before Task 1.

**Files:** Modify: this plan, "Rulings ledger" (only for a mismatch).

- [ ] **Step 1: Base.** `git log --oneline main` includes the fixes-and-hardening plan's results commit (its Task 20). Record `grep -n "PROTO_VERSION: u32" crates/jetty-protocol/src/lib.rs` in the Rulings ledger; this plan does not change it.
- [ ] **Step 2: Re-verify against the landed fixes plan.** Its Task 17 (restart an incompatible server) was planned to change `jetty_ui::conn::Transport` and `SocketTransport::new` (Task 9 depends on them), `Router::new`, `Router::run`, `jetty_server::run`, the `TestServer` constructors in `crates/jetty-server/tests/common/mod.rs` and `crates/jetty-server/tests/lifecycle.rs` (Task 6 depends on them), and to add an ADR: record its number (Task 12's ADR takes the next free number when it is written; the shell-integration plan also adds one). Confirm the symbols this plan cites from that plan's other tasks still exist as described: `Router::guarded` (`router/commands.rs`); `Outbox::msg -> bool`, `MAX_QUEUED_MSGS`, `MAX_QUEUED_BYTES`, `queued_size` (`client.rs`); `write_update`, `write_or_drop`/`write_or_drop_with`, `write_latest`, `closing`, `lock_responsive` (`session.rs`); `until_stable`, `rebuild_rows(.., all, ..)` (`crates/jetty-render/src/pipeline.rs`); `LineTracker::after_parse` (`crates/jetty-term/src/lines.rs`); `TermState::text_between_abs`, `TermState::line_base`; `ClientMsg::SelectTextAbs`; `jetty_ui::term_view::selection_survives`; `crates/jetty-server/tests/isolation.rs`.
- [ ] **Step 3:** A mismatch that changes a task's interface: record a ruling and adapt the task before starting it. One that reopens an owner decision: stop and ask.

---

### Task 1: Headless profile of the server path

Profiles before any optimization (spec §7, ADR-0009). No product code changes.

**Files:**
- Modify: `tools/jetty-drainbench/src/main.rs` (arguments, thread stats, `#[cfg(test)] mod tests`)
- Modify: `scripts/bench-common.sh` (file checks per script)
- Create: `scripts/bench-headless.sh`, `scripts/profile-headless.sh`
- Modify: this plan, "Results: baseline (headless)"

**Interfaces:**
- Produces: `jetty-drainbench [--runs N] [--grid COLSxROWS] [--hz HZ] [--scrollback N] [--thread-stats] (FILE | --cmd CMD)`; `scripts/bench-headless.sh` (env `A=<drainbench binary> [B=<drainbench binary>] ROUNDS=5 MAX_SECS=3 CASES="…"`), prints per case the median for A (and B, and B/A); `scripts/profile-headless.sh CASE` (`CASE` is `cat` or a vtebench case; env `CALLGRAPH=1` refuses unless `perf_event_paranoid ≤ 1`), writes `target/profile/headless-<case>.{data,txt,stat.txt}`; `scripts/bench-common.sh` function `require FILE...`.

- [ ] **Step 1: Write the failing tests** in `tools/jetty-drainbench/src/main.rs`:
  - `cmd_and_file_are_exclusive`: `parse_args_from(["--cmd", "true", "f"])` is an error; `["--cmd", "true"]` gives `Workload::Cmd("true")`; `["f"]` gives `Workload::Cat(path)`.
  - `schedstat_parses_runtime_ns`: `parse_schedstat("123456789 42 7\n") == Some(123_456_789)`.
  - `status_parses_context_switches`: from a `/proc/<pid>/task/<tid>/status` sample, `parse_ctxt(..) == Some((voluntary, nonvoluntary))`.
  - `thread_deltas_pair_by_tid`: `deltas(before, after)` pairs threads by tid and reports each with its name, the CPU ms and switch deltas; threads present only after are reported from zero. The sample names are the kernel's 15-byte `comm` values: `jetty-pty-read-`, `jetty-pty-write`, `jetty-session-1`, `jetty-client-re`, `jetty-router`, `jetty-accept`.
- [ ] **Step 2:** `cargo test -p jetty-drainbench` — FAIL (functions missing).
- [ ] **Step 3: Implement** in `main.rs`: `enum Workload { Cat(PathBuf), Cmd(String) }`, `fn parse_args_from(it: impl Iterator<Item = String>) -> anyhow::Result<Args>` (`parse_args` calls it), `fn parse_schedstat(s: &str) -> Option<u64>`, `fn parse_ctxt(s: &str) -> Option<(u64, u64)>`, `struct ThreadStat { tid: u32, name: String, cpu_ns: u64, vcsw: u64, nvcsw: u64 }`, `fn snapshot_threads() -> Vec<ThreadStat>` (reads `/proc/self/task/<tid>/{comm,schedstat,status}`), `fn deltas(before: &[ThreadStat], after: &[ThreadStat]) -> Vec<ThreadStat>`. The shell command becomes `read x; s=…; <cat FILE | CMD>; e=…; echo $s $e >> OUT`. With `--thread-stats`, snapshot just before sending the `\n` and after `wait_times`, and print one line per thread with `tid`, `name`, `cpu_ms`, `vcsw`, `nvcsw`. Threads are paired by tid within one run; the name is for display only. Linux truncates thread names to 15 bytes, so every terminal's reader shows as `jetty-pty-read-` (check: `cat /proc/<pid>/task/*/comm`).
- [ ] **Step 4:** `cargo test -p jetty-drainbench` — PASS (name the count).
- [ ] **Step 5: Scripts.** `bench-common.sh`: replace the fixed existence loop with `require FILE...` (prints the same "missing: … (build jetty with …)" message); `bench-slice.sh` and `bench-idle-mem.sh` call `require` with their current file lists, so their behavior is unchanged. `bench-headless.sh`: sources `bench-common.sh`, `require "$VTE_BIN" "$DATA" "$A"`; for each round and each case it runs A then B (interleaved), `cat` as `$A --runs 1 $DATA` (drain ms) and vtebench cases as `$A --runs 1 --cmd "$VTE_BIN --max-secs $MAX_SECS -b $VTE_BENCHMARKS/$case --dat $OUT/hl-$tag-$case-$round.dat"`, then prints per case the median (ms) for A and B and B/A, plus sample counts (vtebench medians from the `.dat` samples, `cat` from drainbench's `drain` line; with no `B`, A alone). `profile-headless.sh CASE`: starts one longer run (`MAX_SECS=10` for vtebench; `--cmd "cat $DATA $DATA $DATA"` for `cat`), attaches `perf record -F 2999 -m 16 -p <drainbench pid>` (plus `--call-graph dwarf` with `CALLGRAPH=1`) and `perf stat -e cycles:u,instructions:u --per-thread -p <pid>` for its duration, then writes `perf report --stdio --sort comm,dso,sym` and the stat output. Both scripts print `env_report` first.
- [ ] **Step 6: Run** (agent, headless): `cargo build --release -p jetty-drainbench`; `A=target/release/jetty-drainbench ROUNDS=5 scripts/bench-headless.sh` (all 12 cases plus `cat`); `jetty-drainbench --runs 5 --thread-stats $DATA`; `scripts/profile-headless.sh` for `cat`, `scrolling`, `scrolling_fullscreen` and `dense_cells`. Expected: every run completes; the profile files exist and are non-empty.
- [ ] **Step 7: Record** in this plan under "Results: baseline (headless)": the environment (`env_report`), medians per case, per-thread CPU and switch counts for `cat`, and for each profiled case the top 15 symbols per thread with their shares, split into: alacritty parse (`vte`/`alacritty_terminal`), jetty wrapper (`jetty_term`, `jetty_pty`), damage and wake (`jetty_server::damage`, `crossbeam`, futex), libc/syscalls (user-side only at paranoid 2), session snapshot and encode. Record `instructions:u` and `cycles:u` per thread. Note that kernel time is invisible to a flat user profile at paranoid 2: kernel time per thread is `schedstat` CPU minus `cycles:u`-derived user time; state the method used.
- [ ] **Step 8: Commit** `perf(jetty-drainbench): headless workloads, thread stats and profiling scripts` (stage by path: the files above), then `docs: Plan B headless baseline profile`.

---

### Task 2: Criterion baselines for the hot paths

Spec §8 and standards §3 ask for benches of parse→damage→encode and grid apply; none exist (#27). These are the before numbers for Tasks 5–10. No product code changes.

**Files:**
- Modify: `Cargo.toml` (`criterion` entry in `[workspace.dependencies]`, only if its default features fail `cargo deny check`; verify before acting), `Cargo.lock`
- Modify: `crates/jetty-term/Cargo.toml`, `crates/jetty-ui/Cargo.toml`, `crates/jetty-render/Cargo.toml` (`criterion.workspace = true` under `[dev-dependencies]`; `[[bench]] name = "…" harness = false`)
- Create: `crates/jetty-term/benches/pipeline.rs`, `crates/jetty-ui/benches/grid_apply.rs`, `crates/jetty-render/benches/prepare.rs`
- Modify: this plan, "Results: criterion baselines"

**Interfaces:**
- Consumes: public API only: `jetty_term::{TermState, RawRows, encode_rows}`, `alacritty_terminal::{Term, term::Config, event::VoidListener, vte::ansi::Processor}`, `jetty_protocol::{RowBuilder, ServerMsg, TermUpdate, write_msg}` (`TermUpdate` is `#[non_exhaustive]`: start from `TermUpdate::default()`), `jetty_ui::term_view::TermView` and `selection_survives` in the same module (method or function: take the landed form), `jetty_ui::Selection`, `jetty_render::pipeline::{RenderShared, RenderResources}`, `jetty_render::grid::GridView`.
- Produces: bench ids that later tasks re-run and compare: `parse/<case>/bare`, `parse/<case>/term_state` for `<case>` in `scrolling`, `scrolling_fullscreen`, `dense_cells`, `text`; `update/full_103x28`, `update/full_200x50` (take_damage + snapshot_rows + encode_rows); `frame/full_200x50` (`write_msg` of the `TermUpdate` into `io::sink()`); `select/text_between_10k_x_200`, `select/text_between_abs_10k_x_200`; `apply/full_200x50`, `apply/one_row_200x50`, `apply/full_200x50_with_selection`; `prepare/full_200x50`, `prepare/one_row_200x50`.
- Baselines are taken on a tree that contains the fixes-and-hardening plan (Task 0), and re-taken after the pre-Task 5 rebase if it changed hot-path crates (Global Constraints, Base and parallel execution).

- [ ] **Step 1: Payloads.** In `pipeline.rs`, `fn payload(case: Case, cols: u16, rows: u16) -> Vec<u8>` builds about 1 MiB per case, matching the vtebench scripts after the tty's ONLCR (`\n` becomes `\r\n`): `scrolling` repeats `y\r\n`; `scrolling_fullscreen` repeats 26 lines of `cols` copies of `A`..`Z`; `dense_cells` writes every cell with a 256-colour fg/bg SGR and a character (as the vtebench `dense_cells` script does); `text` is plain 80-column lines. The `bare` variant feeds `Processor::advance` on a `Term<VoidListener>` created with `Config { scrolling_history: 10_000, ..Config::default() }` at 103x28; `term_state` feeds `TermState::new(103, 28, 10_000).feed`. Throughput is `Throughput::Bytes`. `TermState::feed` does more than `Processor::advance`: the per-feed event-mutex swap, the OSC scan (`osc.rs`) and `LineTracker::after_parse` (`lines.rs`), which also keeps a sentinel selection in `Term::selection` that alacritty rotates on every scroll. The `bare` `Term` has no selection, so `term_state / bare − 1` measures all of these together. `text_between_10k_x_200` fills 10,000 history lines at 200x50 first (setup, not timed) and times `text_between((-10_000, 0), (49, 199), false)`; `text_between_abs_10k_x_200` times the same span through `text_between_abs` with the current `line_base()` epoch, the path the client's `SelectTextAbs` takes.
- [ ] **Step 2: Grid apply and prepare.** `grid_apply.rs` builds one full 200x50 `TermUpdate` with mixed styles (encode a `TermState` screen with `encode_rows`, or construct rows with `RowBuilder`) and times `TermView::apply` (default `TermView`, so the first iteration resizes; criterion's warm-up absorbs it). `apply/full_200x50_with_selection` times `selection_survives` for a 10-line selection on the live screen followed by `apply`, as the client runs them while a selection is held (`crates/jetty-ui/src/app/session.rs`); `selection_survives` decodes each changed row in the selected range a second time. `prepare.rs` copies `gpu_smoke.rs`'s headless device setup (`block_on`, `request_adapter`); if no adapter is found it prints `no GPU adapter; skipping` and returns. It times `RenderResources::prepare` with every row dirty and with one row dirty, at 200x50, viewport fixed.
- [ ] **Step 3:** `cargo clippy --workspace --all-targets -- -D warnings` and `cargo deny check` pass (benches compile under the workspace lints; each bench file opens with `//!` docs). If `cargo deny check` fails on criterion's default dependencies, set `default-features = false` with the smallest feature set that keeps `cargo bench` working (verify the feature names against criterion 0.8 before acting) and justify it in the commit.
- [ ] **Step 4: Run** (agent; headless, the render bench uses the GPU without a window): `cargo bench -p jetty-term --bench pipeline`, `cargo bench -p jetty-ui --bench grid_apply`, `cargo bench -p jetty-render --bench prepare`. Expected: every id reports a time.
- [ ] **Step 5: Record** under "Results: criterion baselines" every id's median, and two derived lines: wrapper overhead per case = `term_state / bare − 1` (event swap, OSC scan and line tracking together), and the Select All lock hold = the larger of `select/text_between_10k_x_200` and `select/text_between_abs_10k_x_200` (Task 7's budget input).
- [ ] **Step 6: Commit** `test(jetty-term,jetty-ui,jetty-render): criterion benches for parse, update, apply and prepare` (justify criterion's dependency footprint), then `docs: Plan B criterion baselines`.

---

### Task 3: Windowed gate tooling and the `jetty` latency preset

**Files:**
- Modify: `scripts/bench-common.sh` (`preflight`, `postflight`), `scripts/bench-slice.sh`, `scripts/bench-idle-mem.sh`, `scripts/perf-latency.sh`
- Create: `scripts/profile-windowed.sh`
- Modify: `tools/jetty-latency-probe/src/target.rs`, `tools/jetty-latency-probe/src/main.rs` (help text naming presets), `tools/jetty-latency-probe/Cargo.toml` (`tempfile` from dev-dependencies to dependencies), `Cargo.lock`
- Modify: `apps/client/src/main.rs` (hidden `--maximized`, beside the hidden `--attach-workspace`, `--new-workspace` and `--cwd-from`; named in `USAGE`)
- Modify: `docs/engineering/standards.md` §3, the latency bullet

**Interfaces:**
- Produces: `jetty_latency_probe::target::PRESETS == ["alacritty", "spike", "jetty"]`; `Target::Jetty { server: PathBuf, client: PathBuf }` resolving `target/release/jetty-server` and `target/release/jetty` under the repo root; `fn jetty_env(root: &Path, wayland_display: Option<&OsStr>, runtime_dir: Option<&OsStr>) -> Vec<(OsString, OsString)>` (pure); `fn path_socket_listening(table: &str, path: &Path) -> bool` (pure); client flag `--maximized`. Scripts: `bench-slice.sh` env `CASES` (default: all 12), `SPIKE=0|1` (default 0), `ROUNDS`, `ALLOW_NOISY=1`, exit 1 if any gate fails; `bench-idle-mem.sh` prints a PASS/FAIL line per memory and CPU gate, then `INFO` lines for the two-window run; `profile-windowed.sh CASE` writes `target/profile/windowed-<case>.{data,txt}`.

- [ ] **Step 1: Write the failing tests** in `target.rs`'s test module:
  - `jetty_preset_resolves_release_binaries`: `Target::preset("jetty", root)` is `Target::Jetty { server: root/target/release/jetty-server, client: root/target/release/jetty }`; `label()` is `"jetty"`.
  - `jetty_env_is_private_and_wayland_absolute`: `jetty_env(root, Some("wayland-0"), Some("/run/user/1000"))` sets `XDG_RUNTIME_DIR=root/run`, `XDG_STATE_HOME=root/state`, `XDG_CONFIG_HOME=root/cfg`, and `WAYLAND_DISPLAY=/run/user/1000/wayland-0`; an absolute `WAYLAND_DISPLAY` is kept as is; no value points outside `root` except `WAYLAND_DISPLAY`.
  - `jetty_client_line_is_maximized`: the client command line is `[client, "--maximized"]` when maximized and `[client]` otherwise, and never contains `--foreground-server`.
  - `path_socket_listening_requires_listen_flag`: a `/proc/net/unix` table line for the path with flags `00010000` and state `01` is listening; the same path with flags `00000000` (bound only) is not; another path is not.
  - `jetty_check_names_the_build_command`: with missing binaries, `check()`'s message contains `cargo build --release -p jetty-server-app -p jetty-client-app`.
  In `apps/client/src/main.rs` tests: `parses_maximized` (`parse(&["--maximized"])` sets `maximized: true`; default false).
- [ ] **Step 2:** `cargo test -p jetty-latency-probe --lib` and `cargo test -p jetty-client-app` — FAIL.
- [ ] **Step 3: Implement the preset.** `Target::spawn` for `Jetty`: create a private root with `tempfile::TempDir` (justify moving `tempfile` to `[dependencies]` in the commit), `run` with mode 0700, write `cfg/jetty/config.toml` with `shell = ["sh", "-c", "clear; exec cat > /dev/null"]` (the probe's `SHELL`), start `jetty-server --foreground` with `jetty_env`, wait until `path_socket_listening` sees `root/run/jetty/server.sock` (the same 5 s timeout and 10 ms poll as the spike), then start `jetty --maximized` with the same env. `Running` gains the `TempDir` as its last field, so it is removed after `Drop::drop` has killed the children. Client `--maximized`: `native_options()` then `viewport.with_maximized(true)` (verify the egui 0.38 builder method name before acting). Jetty's cursor doesn't blink (no blink code in `jetty-ui`/`jetty-render`; `grep -rn blink crates/jetty-ui crates/jetty-render` finds nothing), so calibration's quiet check needs no option.
- [ ] **Step 4:** the Step 2 commands — PASS (name the counts).
- [ ] **Step 5: Scripts.** `bench-common.sh`: `preflight` fails (exit 2) unless the governor is `performance`, the 1-minute load average is under `MAX_LOAD` (default 1.0) and `loginctl show-session "$XDG_SESSION_ID" -p LockedHint --value` prints `no` (verify on this machine: `loginctl show-session self` fails outside a session, `XDG_SESSION_ID` is set); `ALLOW_NOISY=1` turns the governor and load checks into warnings, never the lock check. `postflight` re-checks the lock and fails the run if the screen locked. `bench-slice.sh`: `CASES` defaults to every directory of `$VTE_BENCHMARKS`; the spike runs only with `SPIKE=1`; the summary adds `alacritty/jetty` per case using the rule in Global Constraints (means under 20 ms) and a `PASS`/`FAIL` at 0.80, and exits 1 on any `FAIL`. `bench-idle-mem.sh`: after the idle measurement, a scrollback run (`jetty_config "seq 1 200000; exec sleep 60"`), server RSS read once it is stable for 2 s, against 10,000,000 + 10,000 × `$COLS` × 24; PASS/FAIL lines for idle CPU ≤ 0.20%, client < 100,000,000, server idle < 10,000,000 and the scrollback budget. Then, for information (no PASS/FAIL, never changes the exit code), a two-window run in the same private environment: `jetty --debug-action toggle_scratch --debug-action toggle_scratch` and `jetty --new-workspace --debug-action toggle_scratch --debug-action toggle_scratch` (each window gets a scratch terminal, shown then hidden; verify it ends hidden before measuring), then idle CPU over 30 s for the server plus both clients and each process's RSS, printed as `INFO` lines. `profile-windowed.sh CASE`: starts the private jetty server and a client running the vtebench case for 10 s, `perf record -F 2999 -m 16 -p <server>,<client>` (comma-separated pids; verify before acting) (`--call-graph dwarf` with `CALLGRAPH=1`, refused unless paranoid ≤ 1), then the report sorted by `comm,dso,sym`. `perf-latency.sh`: when `TARGET_B` is `jetty`, `cargo build --release -p jetty-server-app -p jetty-client-app`; the header comment names the preset. Run `shellcheck` on every changed script if it is installed.
- [ ] **Step 6: Standards §3.** Replace the bullet's text from "The script measures terminal B …" through "Until then it gates the spike only." with: v1 plans run `LATENCY_TARGET=jetty REFRESH_HZ=<monitor Hz> scripts/perf-latency.sh`; the `jetty` preset runs the release server and client in a private XDG environment, so it never touches a running Jetty. The default stays `spike` (ADR-0013 names it).
- [ ] **Step 7: Commit** `feat(jetty-latency-probe): jetty preset in a private environment`, `feat(jetty-client-app): hidden --maximized flag`, `chore(scripts): Plan B gate checks, all vtebench cases, memory budget, windowed profiling` (stage by path).

---

### Task 4: Owner Session 1 — baseline gate run and decisions

**Owner-present** (see Global Constraints). The executing session prepares and records; the owner runs the commands or tells the session to start them, and keeps hands off.

**Files:** Modify: this plan, "Results: baseline (windowed)" and "Decisions after the baseline".

- [ ] **Step 1: Prepare** (agent, before the owner sits down): `cargo build --release --workspace` in this worktree; confirm the spike binaries exist in the primary clone (`spike/target/release/spike-server`, `spike_client`; otherwise ask the owner to run `cd spike && cargo build --release --workspace` there); `mkdir -p target/gate`.
- [ ] **Step 2: Owner:** note the governor (`cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor`) and set `sudo cpupower frequency-set -g performance`; optionally `sudo sysctl -w kernel.perf_event_paranoid=1` for call graphs.
- [ ] **Step 3: Owner:** `SPIKE=1 ROUNDS=3 scripts/bench-slice.sh | tee target/gate/s1-slice.txt`; `scripts/bench-idle-mem.sh | tee target/gate/s1-idle.txt`; `LATENCY_TARGET=jetty REFRESH_HZ=120 scripts/perf-latency.sh | tee target/gate/s1-latency.txt` (the refresh rate of the panel in use); `scripts/profile-windowed.sh scrolling` (with `CALLGRAPH=1` if the sysctl was set) and the same for each case `bench-slice.sh` reported as `FAIL`.
- [ ] **Step 4: Owner restores:** `sudo sysctl -w kernel.perf_event_paranoid=2` and `cat /proc/sys/kernel/perf_event_paranoid` prints `2`; `sudo cpupower frequency-set -g <noted governor>`.
- [ ] **Step 5: Record** the tables (all 12 cases plus `cat`, with spike column; idle and memory; the two-window `INFO` lines; latency p50/p95 per terminal, Δp50, timeouts; the top symbols per thread of the windowed profiles), the environment lines and the preflight/postflight output.
- [ ] **Step 6: Decide, and record each decision with its numbers** (these rules are fixed now):
  - **Server-core cases.** For each failing case, compare headless jetty (Task 1) with windowed jetty. Within 5% of each other: the gap is in the server path → Task 5.
  - **Windowed-only cases.** Windowed more than 10% slower than headless: the client or its interplay matters. If the client's renderer (`GridRenderer::prepare`, `build_row`, `write_buffer`) is ≥ 10% of client samples in the windowed profile of that case, the slot reduction in Task 10 becomes mandatory; otherwise investigate the client profile's top costs as Task 5 candidates.
  - **Latency.** Δp50 over one frame: add a Task 5 item that splits the echo path (server push time with `idle_echo_is_pushed_without_waiting`, client time from receipt to `FrameDone`, present mode). A cause inside egui/wgpu's present path is a **decision to confirm with the owner** (ADR-0002/ADR-0009 toolkit decision).
  - **Memory.** Server RSS over the scrollback budget: find where (alacritty `Row` storage versus allocator high-water mark, e.g. compare RSS before and after a `malloc_trim` in a throwaway experiment). An excess inside `alacritty_terminal`'s storage layout is a **decision to confirm with the owner** (revise the budget or the 10,000-line default). (The spike measured 44 MB after the same `seq` at 103 columns, above the 34.72 MB budget.)
  - **Client memory.** ADR-0014 measured 96,816 KiB for one window, a margin of about 0.9 MB. Client RSS ≥ 100,000,000, or within 1,000,000 of it: break it down from `/proc/<pid>/smaps` (heap, GPU driver and wgpu mappings, font and atlas memory) and record the shares. A Jetty-owned excess (atlas sizes, font loading, per-terminal buffers) becomes a Task 5 candidate, kept on an RSS A/B by the Task 5 rule applied to RSS. An excess outside Jetty-owned code (wgpu, the driver, egui) is a **stop-and-ask** for the owner (revise the budget, or ADR-0002/ADR-0009/ADR-0014's choices); it is not decided by this plan.
  - **Two windows** (information only): record the figures beside the one-window ones; they decide nothing here. Per-client idle costs (Task 9's poll) add up per window.
  - **Already passing.** A gate that passes here still runs in Task 12; a later task may not regress it.
- [ ] **Step 7: Commit** `docs: Plan B windowed baseline and decisions`.

---

### Task 5: Close the server-core gap (evidence-led)

Plan A's diagnosis left `cat` at 1.07× the spike and attributed the rest to kernel read time on the parse thread; `scrolling` is 0.71 of Alacritty, which needs at least an 11% cut in jetty's time (107 ms / 0.80 = 133.75 ms against 150 ms). Alacritty parses on one thread with the same `alacritty_terminal`, so a one-thread path probably exists (Plan A diagnosis).

**Files:** see the table; every candidate is one commit, or is reverted with `git restore <paths>` (never `git stash`).

**Interfaces:**
- Consumes: `scripts/bench-headless.sh` (Task 1), the criterion ids (Task 2), the Task 4 decisions.
- Produces: a candidate ledger in "Results: server-core candidates" (candidate, evidence, A/B numbers, kept or reverted).

**Acceptance rule for a candidate (fixed now):** build the current HEAD's drainbench and copy it to `target/ab/base`; apply the candidate; build it to `target/release`; run `A=target/ab/base B=target/release/jetty-drainbench ROUNDS=5 scripts/bench-headless.sh`. Keep it if the case it targets improves its median by ≥ 2% with the A and B sample ranges not overlapping, and no other case's median regresses by more than 2%. Otherwise revert it.

**Candidates, in order, each only if the evidence named supports it:**
- **C1, release profile:** `[profile.release]` gains `lto = "thin"` and `codegen-units = 1` (keep `debug = 1`). Always tried: it is one line, and the parser and grid code (`Term`, `Grid::scroll_up`, `Row::reset`) are generic code instantiated across crate boundaries. Cost: slower release builds.
- **C2, damage signal and wake:** if `DamageMap::mark`, `ClientDamage::mark`, crossbeam wake or futex symbols are ≥ 3% of the reader thread's samples. Plan A's diagnosis measured "wake only when newly dirty" with no gain, so start from the profile, not that idea.
- **C3, the `TermState::feed` wrapper:** if Task 2's wrapper overhead (`term_state / bare − 1`) is ≥ 3% for a failing case, or `jetty_term` symbols are ≥ 3% of the reader thread: trim what the profile names (the per-feed event mutex swap, the OSC scan in `osc.rs`, `LineTracker::after_parse` in `lines.rs`). Line tracking is a correctness feature (#24): a trim keeps every `jetty-term` line-tracking test passing, including the `known_limitation_*` ones.
- **C4, anything else in jetty-owned code** at ≥ 3% self time in a failing case's profile.
- **Rejected without measurement:** holding the emulator lock across reads (as Alacritty does) breaks standards §1.4 (no locks held across I/O) and the R52 contract pinned by `crates/jetty-pty/src/feed.rs` test `each_read_is_parsed_before_the_next_and_damage_is_signalled_once`; a 64 KiB or 256 KiB batch cap was measured with no effect in Plan A's diagnosis (on the pre-R52 loop).

- [ ] **Step 1:** For each selected candidate: write down the evidence line from Task 1 or Task 4 in the ledger before changing code; if the candidate changes behavior, add or extend a unit test in the touched crate first and show it failing (pure speed changes are pinned by the existing tests plus the A/B).
- [ ] **Step 2:** Apply, `scripts/check.sh` green, A/B per the rule; record the medians, ranges and verdict; commit (`perf(<crate>): …`, with the A/B numbers in the message) or revert.
- [ ] **Step 3:** Re-run the Task 2 benches for every crate a kept candidate touched; a hot-path bench regressing over 10% needs its justification in the commit.
- [ ] **Step 4: Stop rule (decision to confirm with the owner).** Stop and write to the owner, instead of continuing, if after the candidates either:
  - the largest remaining share of a failing case is kernel read/poll time or cross-core wake cost on the reader thread, whose only measured remedy is a separate read thread (R52's rejected design, in tension with ADR-0011); or
  - Task 2 shows the bare `alacritty_terminal` parse itself is slower per byte than Alacritty's end-to-end rate for that case (the cost is inside the library).

  The evidence package: per-thread CPU and switches (`--thread-stats`), user vs kernel split, the flat profiles, the windowed ratio, and, for the first condition, a headless A/B of a read-thread variant built in a throwaway worktree (`scripts/new-worktree.sh v1-perf-exp`, never landed; ask the owner before deleting its branch, which needs `-D`). Options to put to the owner, with costs: supersede ADR-0011 with a read thread; accept a recorded waiver for the case; for the library case, an upstream change or a pinned fork. Nothing in this plan supersedes an ADR on its own.
- [ ] **Step 5:** When every server-core case passes headless by the margin seen in Task 4 (headless improvement ≥ the windowed shortfall), record it and move on; the windowed proof is Task 12.

---

### Task 6: Recently closed is written off the router thread

`Effect::PersistRecentlyClosed` calls `JsonSessionStore::save` (`fsync` and rename) on the router thread (`crates/jetty-server/src/router.rs`, `Router::apply`), so a slow disk stalls every client's commands (#27). `Router::new`, `Router::run`, `jetty_server::run` and the `TestServer` constructors are as Task 0 Step 2 found them; `Router::send` and `broadcast` take `&mut self` and drop a client whose queue refuses a message.

**Files:**
- Create: `crates/jetty-server/src/persist.rs`
- Modify: `crates/jetty-server/src/lib.rs` (`mod persist`; in `run`, build the router before the accept thread so a failed writer spawn leaks nothing), `crates/jetty-server/src/router.rs`
- Test: `crates/jetty-server/src/persist.rs` (unit), `crates/jetty-server/tests/lifecycle.rs`, `crates/jetty-server/tests/common/mod.rs` (`GatedStore`)

**Interfaces:**
- Produces: `pub(crate) struct PersistWriter`; `PersistWriter::spawn(store: Box<dyn SessionStore + Send>) -> io::Result<PersistWriter>` (thread `jetty-persist`); `fn save(&self, items: Vec<SessionRecord>)` (never blocks; a newer pending save replaces an older unwritten one); `fn finish(&mut self)` (closes the queue and joins, so the last save is on disk; idempotent; also run by `Drop`). `Router::new(..) -> Result<Router, ServerError>` (`ServerError::Thread { what: "persist", .. }`). The router loads Recently closed itself before moving the store into the writer. Test helper `common::GatedStore::new() -> (GatedStore, Gate)`: `save` blocks until `Gate::release()`; `Gate::saved() -> Vec<Vec<SessionRecord>>`.

- [ ] **Step 1: Write the failing tests.**
  - `persist.rs` `saves_coalesce_to_the_latest`: a store whose first `save` blocks on a channel; queue saves A, B, C while it blocks; release; after `finish`, the store saw exactly `[A, C]`.
  - `persist.rs` `finish_writes_the_last_save`: `save(A)` then `finish()`; the store saw `[A]`.
  - `lifecycle.rs` `slow_store_does_not_stall_commands`: `TestServer::start_with_config(|cfg| cfg.store = Box::new(gated))`; open a second tab, wait for the 2-tab view, close that tab (its save blocks) and wait for the 1-tab view; then `NewTab`; the 2-tab view arrives within 1 s while the gate is still closed; then release, and `Gate::saved()` has one entry naming the closed session.
- [ ] **Step 2:** `cargo test -p jetty-server persist` and `cargo test -p jetty-server --test lifecycle slow_store_does_not_stall_commands` — FAIL.
- [ ] **Step 3: Implement.** The writer drains its channel after each `recv` and keeps only the newest list before calling `store.save`; save errors are logged at `warn` as today. `Router::run` calls `self.persist.finish()` after joining closing sessions. Also: before `self.terms.clear()` at the end of `run`, call `kill()` on each handle explicitly (Task 7 shares handles with sessions, so dropping the router's copy may not be the last).
- [ ] **Step 4:** the Step 2 tests plus `cargo test -p jetty-server` — PASS (name the counts), including `close_tab_records_recently_closed_and_survives_restart`.
- [ ] **Step 5: Commit** `perf(jetty-server): write Recently closed on its own thread` (stage by path).

---

### Task 7: The router never takes a terminal lock

`router/commands.rs` locks the emulator for `Scroll`, `ScrollToBottom`, `Mouse`, `SelectText` and `SelectTextAbs`, and `TerminalIo::resize` locks it for `Resize`, each inside `Router::guarded` (which contains a panic in the call: it kills that terminal and sends every client a notice). While a PTY reader parses a read, every client's commands wait, and Select All builds the whole scrollback string under the router's wait (#27).

**Decision (this plan's):** the router keeps authorizing (`Router::owned`) and forwards terminal-state commands to the client's session thread, which already waits on terminal locks without blocking its queued messages (`lock_responsive`). A stuck lock then stalls only that client, as ADR-0011 intends for sockets. `Input` and `Paste` stay on the router (they never lock; the writer thread's channel never blocks). The session contains a panic in an op as `Router::guarded` does today; it cannot broadcast, so it reports the panic to the router, which kills the terminal and sends every client the notice. Cost if wrong: a mouse report and a key typed within the same instant may reach the program in either order (both are queued whole; no byte interleaving).

**Files:**
- Modify: `crates/jetty-server/src/router.rs` (`terms: HashMap<TerminalId, Arc<dyn TerminalIo>>`, built with `Arc::from(box)`; `RouterMsg::TerminalPanicked`), `crates/jetty-server/src/router/commands.rs` (`owned` returns `Option<&Arc<dyn TerminalIo>>`; the six commands forward; the tail of `guarded` becomes the `TerminalPanicked` handler), `crates/jetty-server/src/client.rs`, `crates/jetty-server/src/session.rs`
- Test: `crates/jetty-server/tests/session.rs`, `crates/jetty-server/tests/windows.rs`, `crates/jetty-server/src/client.rs` (unit), `crates/jetty-server/tests/common/mod.rs` (`RecordingSpawner`); `crates/jetty-server/tests/isolation.rs` only if a comment's reasoning changes (Step 4)

**Interfaces:**
- Produces (in `client.rs`): `pub(crate) enum TermOp { Resize { cols: u16, rows: u16 }, Scroll(i32), ScrollToBottom, Mouse(MouseEvent), SelectText { start: (i32, u16), end: (i32, u16), block: bool }, SelectTextAbs { epoch: u32, start: (u64, u16), end: (u64, u16), block: bool } }`; `pub(crate) struct TerminalOp { pub(crate) id: TerminalId, pub(crate) io: Arc<dyn TerminalIo>, pub(crate) op: TermOp }`; `Outgoing::Terminal(TerminalOp)`; `Outbox::terminal(&self, op: TerminalOp) -> bool`. `Shown { id, state }` is unchanged: the session keeps the state `Arc` the router took at show time for its pushes, and calls `io.state()` only inside an op's containment. In `router.rs`: `RouterMsg::TerminalPanicked(TerminalId)`. In `session.rs`: `Session::new` gains the `Sender<RouterMsg>` the client's reader already uses; `deferred: Vec<Deferred>` with `enum Deferred { Show(Vec<Shown>), Terminal(TerminalOp) }`, applied in order after a push; `fn terminal_op(&mut self, op: TerminalOp) -> io::Result<()>`. Test helper `common::RecordingSpawner::new() -> (RecordingSpawner, Arc<Mutex<Vec<(TerminalId, Arc<parking_lot::Mutex<TermState>>)>>>)` wrapping `PtySpawner` (as `tests/isolation.rs`'s `PanickingSpawner` wraps real PTYs).
- Queue budget: an op counts against `MAX_QUEUED_MSGS` and `MAX_QUEUED_BYTES` (`queued_size`'s per-message overhead) like a counted `Msg`. `Outbox::terminal` returns false once the session has ended or the backlog is over a budget, and the router then drops the client as it does for `Outbox::msg` (`drop_overflowed`). The session uncounts an op when it takes it from the channel (including into `deferred`).
- Semantics: Resize calls `io.resize` (logs failure at `warn`) then `self.damage.mark(id)`; `TerminalIo::resize` takes the lock itself, so a Resize blocks this session (never the router) for at most one read's parse. The other ops take the lock with `lock_responsive` (queued messages keep flowing; ops and visibility changes arriving meanwhile are deferred in order). Scroll/ScrollToBottom scroll under the lock then mark; Mouse computes `mouse_report` under the lock and calls `io.write` after releasing it; SelectText and SelectTextAbs build the text under the lock (`text_between`, `text_between_abs`, an empty string when the epoch is stale) and write `ServerMsg::SelectedText` after releasing it. The op carries its own `io`, so it applies to a terminal that is not visible (background tab, hidden scratch terminal). Each op runs inside `catch_unwind`; on a panic the session sends `TerminalPanicked(id)`, answers a SelectText or SelectTextAbs with an empty `SelectedText` (every copy request gets exactly one answer), and carries on. A command for a terminal that is not the client's is still answered by the router (empty `SelectedText` for the two select commands), in queue order with the forwarded ops.

- [ ] **Step 1: Write the failing tests** (state from `common::attach`; the lock-holding ones use `TestServer::start_with_config(|cfg| cfg.spawner = Arc::new(recording))`):
  - `tests/session.rs` `router_stays_responsive_while_a_terminal_lock_is_held`: lock terminal `t`'s state from the test thread; send `Scroll { delta: 3 }` and `SelectTextAbs` for `t`, then `NewTab`; the 2-tab workspace view arrives within 1 s while the lock is held; release; `SelectedText` then arrives.
  - `tests/session.rs` `resize_of_a_background_terminal_applies`: two tabs; with tab 2 active, send `Resize { term: <tab 1's terminal>, cols: 50, rows: 10 }`; select tab 1; its next update has `cols == 50, rows == 10`.
  - `tests/session.rs` `command_after_terminal_exit_is_harmless`: type `exit` in a split pane's terminal and immediately send `Scroll` and `SelectTextAbs` for it; no panic, the session stays up (a later `NewTab` view arrives), and at most one `SelectedText` arrives.
  - `tests/session.rs` `select_all_under_flood_completes`: `yes` running with scrollback 1000 full; `SelectTextAbs` from `scrolled - 1000` of the last update's epoch to the last row, and `SelectText { start: (-1000, 0), end: (27, 79), block: false }`; each gets a non-empty `SelectedText` within 2 s, and updates keep arriving afterwards.
  - `tests/windows.rs` `terminal_op_after_tab_moved_is_harmless`: window A sends `Resize`, `Scroll` and `SelectTextAbs` for terminal `t` of tab T, then `DropTabOutside { tab: T }`, and window B claims it (`ClaimDroppedTab`, as `claimed_drop_moves_the_tab_to_the_claiming_window` does); no panic, A gets exactly one `SelectedText`, both sessions stay up, B's next update for `t` arrives, and commands A sends for `t` after the claim are refused (as in `source_window_cannot_type_into_a_tab_it_gave_away`).
  - `client.rs` unit `terminal_ops_count_against_the_queue_budget`: with no session reading, `Outbox::terminal` returns true up to `MAX_QUEUED_MSGS` queued ops and false after; `uncount` makes room again.
  Existing tests that must keep passing: `tests/session.rs` `select_text_returns_the_text`, `copy_after_scrolling_returns_the_selected_text`, `copy_by_absolute_lines_survives_output`, `selecting_in_a_terminal_that_is_not_the_clients_answers_empty`; `tests/pacing.rs` `large_paste_does_not_block_router`; `tests/isolation.rs` `a_panicking_terminal_call_ends_that_terminal_not_the_server`, `a_panic_while_copying_still_answers_once`; the session unit test `queued_messages_are_written_while_waiting_for_a_terminal_lock`.
- [ ] **Step 2:** `cargo test -p jetty-server --test session`, `cargo test -p jetty-server --test windows terminal_op_after_tab_moved_is_harmless` and `cargo test -p jetty-server --lib terminal_ops_count_against_the_queue_budget`: `router_stays_responsive_while_a_terminal_lock_is_held` FAILS (the router waits on the lock) and the unit test fails to compile (no `Outbox::terminal`). The others are guards and may already pass; record which.
- [ ] **Step 3: Implement** per Interfaces. `lock_responsive` defers `Outgoing::Terminal` like `Show`. Then `grep -n "lock()" crates/jetty-server/src/router.rs crates/jetty-server/src/router/` finds no terminal state lock (the master lock inside `foreground_is_shell` remains: it is held only for one ioctl), and `grep -n "catch_unwind" crates/jetty-server/src/` names the session's op containment.
- [ ] **Step 4:** `cargo test -p jetty-server` — PASS (name the counts). `a_panic_while_copying_still_answers_once` uses an answer as a barrier and explains it by the router handling messages in order; if that reasoning no longer holds with ops on the session thread, correct the comment (the test's assertions stay).
- [ ] **Step 5: Select All budget (fixed now).** If Task 2's Select All lock hold is ≤ 16.7 ms (one 60 Hz frame), record it and stop here. If it is larger: the session extracts selections longer than `SELECT_CHUNK_LINES = 500` lines in chunks with `text_between_abs`, releasing the lock between chunks. Within one epoch a history line (absolute line below `line_base().scrolled`) never changes (`crates/jetty-term/src/lines.rs`), so history chunks need no restart; the part on the live screen is extracted in the last hold. A `SelectText` is converted to absolute lines with `line_base()` under the first hold. If a chunk returns `None` (the epoch changed or the start rotated out), the answer is an empty `SelectedText`, as for a stale `SelectTextAbs`. Tests (in `session.rs`): `chunked_selection_matches_one_shot` (same text as one `text_between_abs` call with no output in between, chunk boundaries inside wrapped lines included) and `chunked_selection_across_an_epoch_change_is_empty`. A reply larger than the 64 MiB frame cap is answered empty by `write_or_drop`; that limit is #31, not this plan's.
- [ ] **Step 6: Commit** `perf(jetty-server): terminal-state commands run on the client's session thread` (stage by path). ADR wording is handled in Task 12.

---

### Task 8: No allocation per push

Each push allocates a frame (`jetty_protocol::write_msg` builds a new `Vec`) and fresh run strings (`RowBuilder::flush` clones `cur`; `finish` allocates the run vector; `snapshot` clears and refills `encoded`) (#27).

**Files:**
- Modify: `crates/jetty-protocol/src/framing.rs`, `crates/jetty-protocol/src/row.rs`, `crates/jetty-protocol/src/lib.rs` (re-export), `crates/jetty-term/src/encode.rs`, `crates/jetty-server/src/session.rs`, `crates/jetty-term/benches/pipeline.rs` (`frame/` uses `write_msg_buf`)
- Test: `crates/jetty-protocol/src/framing.rs`, `crates/jetty-term/src/tests.rs`, `crates/jetty-server/src/session.rs`

**Interfaces:**
- Produces: `pub fn write_msg_buf<W: Write, T: Serialize>(w: &mut W, msg: &T, buf: &mut Vec<u8>) -> io::Result<()>` (same bytes and errors as `write_msg`, which now delegates to it with a fresh buffer); `pub const FRAME_BUF_KEEP: usize = 1024 * 1024`; `pub fn recycle_frame_buf(buf: &mut Vec<u8>)` (after a frame larger than `FRAME_BUF_KEEP`, replaces the buffer with one of 64 KiB capacity). `RowBuilder::finish_into(&mut self, index: u16, row: &mut EncodedRow)` (reuses `row`'s run and zero-width strings; `finish` delegates). `jetty_term::encode_rows(raw, builder, out)` keeps its signature but now **replaces** `out`'s contents, reusing its rows; surplus rows go back to the builder's pool. The session owns one frame buffer (`frame: Vec<u8>`), and every session write goes through `write_msg_buf` with it: `write_update` (its `write` closure), `write_or_drop`/`write_or_drop_with`, `write_latest` (and `closing`, which calls `write_or_drop`) and `lock_responsive` take `&mut Vec<u8>`; `recycle_frame_buf` runs after each write. `write_msg_buf` encodes the whole frame and checks `body > MAX_FRAME` before writing any byte, returning `InvalidData` as `write_msg` does: `write_update` splits an oversized update on that error and `write_or_drop` answers an oversized `SelectedText` with an empty one, so neither may meet a partly written frame.

- [ ] **Step 1: Write the failing tests.**
  - `framing.rs` `write_msg_buf_matches_write_msg_and_reuses_capacity`: bytes equal `write_msg`'s for a `ServerMsg::TermUpdate`; a second, smaller message leaves `buf.as_ptr()` unchanged.
  - `framing.rs` `write_msg_buf_rejects_an_oversized_frame_before_writing`: a message whose body exceeds `MAX_FRAME` returns `InvalidData` and the writer received zero bytes.
  - `framing.rs` `frame_buffer_shrinks_after_a_large_message`: after writing a 4 MiB `SelectedText` and `recycle_frame_buf`, `buf.capacity() <= 64 * 1024`; after a 10 KiB frame, capacity is kept.
  - `tests.rs` `encode_rows_reuses_buffers` (state as in `snapshot_rows_reuses_buffers`): encode a styled screen twice into the same `out`; every `out[i].runs[j].text.as_ptr()` is unchanged; then encode 5 rows, then 24 rows, and the text still equals the screen (`encode_rows_matches_screen`'s check).
- [ ] **Step 2:** `cargo test -p jetty-protocol framing` and `cargo test -p jetty-term encode_rows_reuses_buffers` — FAIL (`write_msg_buf_rejects_an_oversized_frame_before_writing` fails to compile until `write_msg_buf` exists).
- [ ] **Step 3: Implement** per Interfaces. `postcard::to_extend` takes the `Vec` by value and returns it (as `write_msg` already uses it), so `write_msg_buf` moves `buf` in and puts it back. `snapshot` in `session.rs` stops clearing `encoded` (`write_update` already returns the row buffer for reuse; its split path may allocate, which is the rare oversized case). The existing `session.rs` unit tests for splitting and dropping (`oversized_update_is_split_not_dropped`, `unframeable_single_row_is_dropped_and_nothing_counts_as_written`, `oversized_selected_text_is_answered_with_an_empty_one`, `other_write_errors_end_the_push`) keep passing.
- [ ] **Step 4:** `cargo test --workspace` — PASS (name the counts); `golden.rs` unchanged and passing.
- [ ] **Step 5:** `cargo bench -p jetty-term --bench pipeline -- update frame`: record before (Task 2) and after; a regression over 10% needs its justification.
- [ ] **Step 6: Commit** `perf(jetty-protocol,jetty-term,jetty-server): reuse frame and row buffers across pushes`.

---

### Task 9: The client's connection reader blocks instead of polling

`jetty-ui/src/conn.rs` wakes every 100 ms (`POLL`) and sets the socket's read timeout on every call (`SocketTransport::recv_timeout`) only to notice a dropped `Connection`; `Drop` already shuts the socket down (#27). Each window is its own client process (ADR-0014), so these wakeups add up per open window. `Transport` and `SocketTransport` are as Task 0 Step 2 found them; `Connection::new` takes the `AttachTo` target after the transport.

**Files:** Modify `crates/jetty-ui/src/conn.rs` (code and its tests).

**Interfaces:**
- Produces: `Transport::recv(&self) -> io::Result<ServerMsg>` (blocks until a message; end of stream, including after `close`, is `Err(ErrorKind::UnexpectedEof)`), replacing `recv_timeout`; `Transport::close(&self)` becomes required and must wake a blocked `recv`. `POLL` is removed; `SocketTransport::new` sets no read timeout. `read_loop` checks `stop` after each message; on an error after `stop` was set it returns without changing the state.

- [ ] **Step 1: Write the failing test** `close_wakes_a_blocked_reader`: a fake transport whose `recv` blocks on a channel until `close()` (then returns `UnexpectedEof`) and signals a `returned` channel; script `Welcome`, wait for `Ready`, drop the `Connection`; `returned.recv_timeout(1 s)` succeeds and the fake recorded exactly one `recv` call after `Welcome`. Convert the existing fakes (`Fake`, `Shared2`) to the blocking `recv`; keep every existing test's assertions.
- [ ] **Step 2:** `cargo test -p jetty-ui conn` — FAIL (does not compile against `recv`).
- [ ] **Step 3: Implement** per Interfaces.
- [ ] **Step 4:** `cargo test -p jetty-ui` — PASS (name the counts).
- [ ] **Step 5: Commit** `perf(jetty-ui): connection reader blocks until a message or close`.

---

### Task 10: Renderer — no rebuild on viewport change, one write per run of rows, slots on evidence

`GridRenderer::prepare` (`crates/jetty-render/src/pipeline.rs`) rebuilds every row when `viewport_px` changes, although instance positions are in pixels and only the uniform and the clear quad depend on the viewport (`shader.wgsl` divides by `u.viewport`); `rebuild_rows` issues one `write_buffer` per row; each cell has `SLOTS_PER_CELL = 7` instances of 40 bytes (#27). Viewport-only changes are common: dragging the scratch terminal's bottom edge changes its viewport every frame, and its rows change only at cell boundaries. After an atlas eviction mid-build, `prepare` runs `rebuild_rows(.., all: true, ..)` again until the atlas epoch settles (`until_stable`, at most `MAX_REBUILD_PASSES`).

**Files:**
- Modify: `crates/jetty-render/src/pipeline.rs`; Test: `crates/jetty-render/tests/gpu_smoke.rs` (`#[ignore]`, needs a GPU; run with `-- --ignored`)
- Only if the slot rule fires: `crates/jetty-render/src/grid.rs`, `crates/jetty-render/src/shader.wgsl`, `crates/jetty-render/src/atlas.rs`, `crates/jetty-render/src/boxdraw.rs`

**Interfaces:**
- Produces: `PrepareStats::row_writes: u32` (number of `write_buffer` calls for row instances). Both `rows_rebuilt` and `row_writes` count every pass of one `prepare`, including the `until_stable` re-passes (a full re-pass is one run of rows, so one write). A viewport-only change rewrites the uniform and the clear instance and rebuilds no rows.

- [ ] **Step 1: Write the failing tests** in `gpu_smoke.rs` (device and grid setup as in `renders_grid_offscreen`):
  - `viewport_change_rebuilds_no_rows`: prepare a 6x3 grid; prepare again with no dirty rows and a different `viewport_px`; `rows_rebuilt == 0`; the offscreen render at the new viewport still shows the red cell at its pixel position.
  - `contiguous_dirty_rows_are_one_write`: a fresh 6x3 grid (all rows dirty) gives `row_writes == 1`; a later prepare with dirty rows `{0, 1, 2}` gives `1`; with `{0, 2}`, `2`. The grid's glyphs fit the atlas, so no re-pass runs (assert the epoch is unchanged).
- [ ] **Step 2:** `cargo test -p jetty-render --test gpu_smoke -- --ignored` — the two new tests FAIL.
- [ ] **Step 3: Implement:** split `full` into `rebuild` (atlas epoch, grid dims, capacity growth) and `viewport_changed`; build consecutive dirty rows into `scratch` and write each run once, in both `rebuild_rows` modes (dirty rows and `all`).
- [ ] **Step 4:** the Step 2 command — PASS, including `renders_grid_offscreen` (name the counts); `cargo bench -p jetty-render --bench prepare` before/after recorded.
- [ ] **Step 5: Slot rule (fixed now).** Reduce `SLOTS_PER_CELL` from 7 to 2 only if Task 4 made it mandatory (client renderer ≥ 10% of client samples in a failing case) or Task 12's first run fails a gate with the client implicated. Otherwise file an issue "renderer: 7 instance slots per cell" with the Task 4 profile share and the `prepare/full_200x50` time, linked to this plan and #27, and stop. If it fires, the design is: per cell one `cell` instance (background plus underline and strike drawn by the fragment shader from flags; `Instance` gains `color2: [u8; 4]` and `flags: u32`) and one `glyph` instance; box and block characters are rasterized into the atlas at cell size from `boxdraw::box_segments` (alpha kept) instead of up to four fill quads. `renders_grid_offscreen` pins the pixels (block, box line, underline, emoji); add `underline_and_strike_render_from_the_cell_instance`.
- [ ] **Step 6: Commit** `perf(jetty-render): viewport changes skip row rebuilds; one buffer write per run of rows` (and the slot commit if it fired).

---

### Task 11: Rebase before the closing gate

- [ ] **Step 1:** `git -C <worktree> tag -f pre-rebase-backup HEAD`; `git -C <worktree> -c rerere.enabled=false -c rerere.autoupdate=false rebase main`.
- [ ] **Step 2:** `git diff --name-only $(git merge-base main pre-rebase-backup) main` and compare with this plan's file table; read every file both sides changed (expect the shell-integration plan in `crates/jetty-server/src/{router.rs, router/commands.rs, lib.rs, client.rs, damage.rs}`, `crates/jetty-server/tests/common/mod.rs`, `apps/client/src/main.rs`, `tools/jetty-drainbench/src/main.rs`, `crates/jetty-term/src/{term.rs, osc.rs, tests.rs}`, `crates/jetty-protocol/src/lib.rs`, `crates/jetty-ui/src/conn.rs`). Carry its changes through moved code (for example a terminal command it adds to or changes in `router/commands.rs`, which Task 7 moves to the session thread with the same panic containment).
- [ ] **Step 3:** `scripts/check.sh` green (name the counts); `A=target/release/jetty-drainbench ROUNDS=5 scripts/bench-headless.sh` shows no case more than 2% slower than the last Task 5 run; if it does, find the commit before Task 12.

---

### Task 12: Owner Session 2 — closing gate, results, docs, landing

**Owner-present** for Steps 1–3.

**Files:** see the table.

- [ ] **Step 1: Prepare** as Task 4 Step 1 (fresh `cargo build --release --workspace` on the rebased tree).
- [ ] **Step 2: Owner:** governor as Task 4 Step 2 (no sysctl needed); `SPIKE=1 ROUNDS=3 scripts/bench-slice.sh | tee target/gate/s2-slice.txt`; `scripts/bench-idle-mem.sh | tee target/gate/s2-idle.txt`; `LATENCY_TARGET=jetty REFRESH_HZ=120 scripts/perf-latency.sh | tee target/gate/s2-latency.txt`; restore the governor.
- [ ] **Step 3: Verdict.** Every gate in Global Constraints passes: `bench-slice.sh` exit 0 with 12 `PASS` lines plus `cat`, `bench-idle-mem.sh` all `PASS`, `perf-latency.sh` exit 0. Any failure: record it, go back to Task 5 (or the owner decision it calls for), and repeat this task (another Session 2).
- [ ] **Step 4: Record** "Results: closing gate" (tables as Task 4, plus jetty/spike for `cat`), and the rulings ledger. The `cat` waiver closes on the §7 bar (`cat` ≥ 0.80 of Alacritty; Owner decisions), since the spike is no longer a target (#4). Add one line under Plan A's gate decision: "Waiver closed by Plan B (`<sha>`)" with the numbers.
- [ ] **Step 5: Docs.**
  - A new ADR (`docs/adr/NNNN-server-threading.md`, the next free number when it is written; the fixes and shell-integration plans each add one) supersedes ADR-0011 (Owner decisions); ADR-0011 changes only its status line (`Superseded by NNNN`). The new ADR states the server's threads and rules as they stand: per terminal, the reader/parser (parsing each read under the emulator lock) and the writer, plus a short-lived kill thread and, when a spawn fails after the child started, a short-lived reap thread; one client process per window (ADR-0014), and per client a reader and a session thread, the session owning all writes to its socket and running terminal-state commands with their panics contained (Task 7); bounded client queues (workspace views, the Recently closed list and busy flags coalesced, other messages and terminal commands counted against `MAX_QUEUED_MSGS`/`MAX_QUEUED_BYTES`, a client over budget dropped); the router, which owns the model and the handles, applies commands and never takes a terminal lock or writes a socket; the `jetty-persist` writer (Task 6); the accept thread plus a short-lived handshake thread per connection (`Hello` then `Attach` within one total deadline). It keeps ADR-0011's rejected alternatives and R52's reasoning by reference.
  - ADR-0002 and ADR-0009 status lines: latency confirmed for the v1 client (`<date>`, Δp50 from Step 2), if the latency gate passed.
  - Standards §3: name the bench targets (`jetty-term` `pipeline`, `jetty-ui` `grid_apply`, `jetty-render` `prepare`) as the hot-path benches.
- [ ] **Step 6: Issues** (comments name the results section and the sha): #27 lists each item's outcome (fixed in task N, or the issue filed in Task 10/Task 5); #5, #3 and #4 (conditions now enforced by `scripts/bench-common.sh` preflight; spike numbers obsolete as a target) close after landing; every deferred finding gets its own issue linked to this plan. #31 and #38 are not closed by this plan; add a comment with any figure this plan measured for them.
- [ ] **Step 7: Commit** `docs: Plan B results, gate closed` (stage by path); `bash scripts/land.sh` from the worktree (the gate runs: code changed); report `land: LANDED <sha>` and check `git merge-base --is-ancestor <sha> main`. Then close the issues by hand: `gh issue close <n> --comment "landed in <sha>"` (`main` isn't pushed yet, so `Fixes #` closes nothing). Remove the worktree and branch as separate commands, without `--force`.

---

## Results

### Status: paused after Task 6 (owner, 2026-12-07)
Features come first; the rest of this plan becomes a later, focused performance wave. Issue #5 stays open.
- **On `main`:** Tasks 0-3 (headless and windowed tooling, the `jetty` latency preset, gate scripts), Task 1 and Task 2 baselines
  (below), Task 6 (Recently closed written on the `jetty-persist` thread).
- **Not landed — parked:** Task 7 (router to session terminal ops, including the shell-integration re-run's bracketed-paste read
  made lock-free) is implemented on branch `plan/v1-perf-task7-parked` (`de07f59`, gate green: 743 passed, 0 failed); its task
  review was in progress when the plan paused. The feature plans edit the router next, so it is rebased and reviewed when the wave
  resumes, not landed now.
- **Not started:** Task 4 (owner Session 1, windowed baseline), Task 5 (server-core gap, evidence-led; needs a quiet machine),
  Tasks 8-10, the Task 11 rebase, Task 12 (owner Session 2, closing gate, ADR, results).
- **Resuming:** rebase first; if the rebase changes any file under `crates/jetty-{term,pty,server,protocol,ui,render}`, re-run
  `scripts/bench-headless.sh` and the Task 2 benches and use those as the before numbers (Global Constraints). Session 1 measures
  the tree the wave starts from.

### Results: baseline (headless)
Measured on `plan/v1-performance` rebased onto main ac14aa3 (fixes and shell-integration plans landed), release build, headless (`jetty-drainbench`, in-process server, 103x28, 10,000 scrollback). Raw logs: `target/profile/` (profiles) and the session scratchpad (`headless.log`, `threadstats.log`); neither is in the repo.

**Environment** (`env_report`; `preflight` passed, load 0.74 at start)

| governor | load average (1/5/15 min) | kernel | cpu | session |
|---|---|---|---|---|
| performance | 0.74 1.91 1.77 | 7.3.7-2-cachyos | AMD RYZEN AI MAX+ PRO 395 w/ Radeon 8060S | wayland / KDE |

`sqlservr` used about 30% of one core in the background throughout (also `plasma-systemmonitor` ~19%, `typesense-server` ~7% at the last check). `perf_event_paranoid` is 2: flat user-space profiles only. The 15-minute load average was still elevated by the preceding build.

**Medians** (`A=target/release/jetty-drainbench ROUNDS=5 MAX_SECS=3 scripts/bench-headless.sh`; `cat` is the drain time of the 100 MB file in ms, n = rounds; vtebench cases are per-sample ms, n = samples over 5 rounds)

| case | median ms | min | max | n |
|---|---:|---:|---:|---:|
| cat | 848.8 | 830.0 | 868.5 | 5 |
| cursor_motion | 5.0 | 4.0 | 7.0 | 2821 |
| dense_cells | 8.0 | 7.0 | 10.0 | 1846 |
| light_cells | 5.0 | 4.0 | 9.0 | 2752 |
| medium_cells | 6.0 | 5.0 | 10.0 | 2420 |
| scrolling | 151.0 | 135.0 | 158.0 | 85 |
| scrolling_bottom_region | 151.0 | 141.0 | 160.0 | 101 |
| scrolling_bottom_small_region | 150.0 | 144.0 | 158.0 | 101 |
| scrolling_fullscreen | 6.0 | 5.0 | 9.0 | 429 |
| scrolling_top_region | 150.0 | 140.0 | 161.0 | 102 |
| scrolling_top_small_region | 149.0 | 138.0 | 159.0 | 104 |
| sync_medium_cells | 6.0 | 5.0 | 8.0 | 2371 |
| unicode | 4.0 | 4.0 | 6.0 | 3090 |

vtebench samples are whole milliseconds (the `.dat` resolution), so the sub-10 ms cases are coarse. The separate `--runs 5 --thread-stats` run of `cat` gave drain median 773.9 ms (min 754.8, max 843.3, n=5), 75 ms under the 848.8 ms above; the two were separate invocations (one run per process in the script, five in one process here). Task 5's A/B rule runs `bench-headless.sh`, so the `cat` baseline for it is 848.8 ms (range 830.0-868.5); the 773.9 ms single-process figure is context only.

**Per-thread CPU and switches, `cat`** (`jetty-drainbench --runs 5 --thread-stats --grid 103x28 $DATA`; cpu_ms from `/proc/self/task/<tid>/schedstat`; `vcsw`/`nvcsw` voluntary/involuntary context switches; runs 1-5)

| thread | cpu_ms (runs 1-5) | vcsw (runs 1-5) | nvcsw (runs 1-5) |
|---|---|---|---|
| jetty-pty-read- | 831.6, 838.7, 750.6, 769.2, 769.0 | 50, 51, 51, 57, 53 | 70, 18, 10, 27, 17 |
| jetty-session-1 | 2.6, 2.6, 2.6, 2.5, 2.6 | 243, 246, 234, 237, 240 | 2, 3, 2, 5, 3 |
| drainbench-clie (client) | 1.0, 0.8, 0.7, 0.8, 0.8 | 61, 80, 65, 60, 69 | 0, 0, 0, 2, 3 |
| jetty-client-re | 0.3, 0.4, 0.3, 0.3, 0.4 | 99, 94, 84, 93, 88 | 0, 1, 0, 1, 1 |
| jetty-drainbenc (main) | 2.0, 4.5, 2.9, 0.9, 0.8 | 165, 165, 149, 154, 154 | 2, 0, 2, 1, 0 |
| jetty-router | 0.1, 0.0, 0.0, 0.1, 0.1 | 2 | 0 |
| jetty-pty-write | 0.0 | 1 | 0 |

Drain ms per run: 836.6, 843.3, 754.8, 773.9, 773.0. The reader thread carries 99% of the CPU; the session thread (damage, snapshot, encode) costs 2.6 ms for the whole 100 MB.

**Per-thread `cycles:u` and `instructions:u`** (`perf stat -e cycles:u,instructions:u --per-thread -p <pid>` over the profile runs: `cat` = three passes of the file; vtebench cases = `MAX_SECS=10`). "CPU ms" is schedstat from the same run. Reader = `jetty-pty-read-`.

| case | thread | cycles:u (M) | instructions:u (M) | IPC | CPU ms |
|---|---|---:|---:|---:|---:|
| cat x3 | reader | 10,581.8 | 37,024.7 | 3.50 | 2553.9 |
| cat x3 | session | 44.2 | 109.1 | 2.47 | 20.2 |
| cat x3 | client | 10.0 | 9.6 | 0.96 | 6.1 |
| cat x3 | client-re | 2.4 | 0.1 | - | 3.4 |
| scrolling | reader | 10,527.5 | 31,177.4 | 2.96 | 7920.3 |
| scrolling | session | 139.8 | 416.7 | 2.98 | 50.3 |
| scrolling | client | 15.2 | 17.7 | 1.17 | 9.0 |
| scrolling | client-re | 3.6 | 0.5 | - | 5.4 |
| scrolling_fullscreen | reader | 18,109.9 | 62,190.0 | 3.43 | 8231.7 |
| scrolling_fullscreen | session | 126.8 | 397.3 | 3.13 | 50.3 |
| scrolling_fullscreen | client | 19.8 | 17.2 | 0.87 | 11.6 |
| scrolling_fullscreen | client-re | 4.4 | 0.5 | - | 6.5 |
| dense_cells | reader | 35,502.9 | 176,557.9 | 4.97 | 9934.8 |
| dense_cells | session | 383.5 | 1,354.4 | 3.53 | 103.1 |
| dense_cells | client | 373.3 | 1,112.4 | 2.98 | 93.4 |
| dense_cells | client-re | 2.9 | 0.5 | - | 5.2 |

`jetty-router` is about 2 M cycles and 0.2 M instructions in every case.

Switches (vcsw / nvcsw), reader thread: cat x3 159 / 83; scrolling **1,290,602** / 404; scrolling_fullscreen 978,660 / 334; dense_cells 2,613 / 422. Session thread vcsw / nvcsw: cat x3 736 / 13; scrolling 6,226 / 102; scrolling_fullscreen 5,610 / 109; dense_cells 4,057 / 79.

**Kernel time method.** At paranoid 2 kernel time is invisible to perf, so per thread: user_ms = `cycles:u` / 5.1875 GHz (`cpuinfo_max_freq`, governor performance; an estimate, the real clock may be lower, which would make user time larger and kernel time smaller), kernel_ms = schedstat CPU ms - user_ms. Reader thread:

| case | CPU ms | est. user ms | est. kernel ms | kernel share |
|---|---:|---:|---:|---:|
| cat x3 | 2553.9 | 2039.8 | 514 | 20% |
| scrolling | 7920.3 | 2029.4 | 5891 | 74% |
| scrolling_fullscreen | 8231.7 | 3491.0 | 4741 | 58% |
| dense_cells | 9934.8 | 6843.8 | 3091 | 31% |

scrolling is dominated by kernel time on the reader thread, with 1.29 M voluntary switches in 10 s: vtebench writes tiny chunks and the reader wakes once per chunk. The 15% `[k] 0000000000000000` samples in the scrolling profile are unresolved; whether they relate to that kernel time is unproven (no call graph at paranoid 2).

**Profiles: top 15 symbols per thread** (the reader thread in the main tables; session and client threads in their own tables after each; the other threads by symbol count; flat, `perf report --stdio --sort comm,dso,sym`, `-F 2999 -m 16`; shares are of all samples of the run, user-side only; the reader is 98%+ of them). Classes: P = alacritty parse (`vte` / `alacritty_terminal`), W = jetty wrapper (`jetty_term`, `jetty_pty`), D = damage and wake (`jetty_server::damage`, `crossbeam`, futex), L = libc / syscalls / vdso (user side), S = session snapshot and encode (`jetty_term::encode`, `RowBuilder`, `take_damage`, and `jetty_protocol`/`postcard` serialize on the session thread), C = client-side decode in the drainbench client thread (not a server cost), K = unattributed kernel samples (`[k]`/`[unknown]`, address 0), O = other std. The "By class" lines classify every row of every thread by these rules; the per-thread tables carry the bucket per row (libc rows are L even when libc is called from session or client code; unresolved libc addresses are shown as `libc 0x...`).

`cat` (7,740 samples)

| % | class | symbol |
|---:|:-:|---|
| 41.86 | P | `Term<Listener> as Handler>::input` |
| 19.91 | P | `Row<Cell>::reset::<Color>` |
| 14.90 | W | `jetty_term::term::TermState::feed` |
| 5.67 | P | `vte::ansi::attrs_from_sgr_parameters` |
| 3.55 | P | `Term as Handler>::terminal_attribute` |
| 3.37 | O | `core::str::converts::from_utf8` |
| 2.56 | P | `Term::scroll_up_relative` |
| 2.42 | P | `vte::params::ParamsIter::next` |
| 2.01 | P | `vte::Parser<1024>::action_csi_dispatch` |
| 1.19 | O | `memchr_raw::find_avx2` (OSC scan) |
| 0.60 | P | `Cell::set_underline_color` |
| 0.53 | P | `Grid::scroll_up` |
| 0.39 | P | `Performer as Perform>::execute` |
| 0.16 | W | `LineTracker::update` |
| 0.16 | K | `[k] 0000000000000000` |

By class (share of all samples, all threads, user side): P 79.6%, W 15.1%, D 0.1%, L 0.2%, S 0.2%, C 0.1%, K 0.2%, O 4.7% (rows sum to 100.0% after rounding).

Session thread `jetty-session-1`: 33 symbols, 0.30% of samples; top 15 (bucket in the second column):

| % | bucket | symbol |
|---:|:-:|---|
| 0.11 | S | `<encode::RawRow>::fill::<iter::adapters::map::Map<ops::range::Range<us...` |
| 0.07 | S | `<row::RowBuilder>::push_cell` |
| 0.02 | D | `cb::select::run_select` |
| 0.02 | L | `__vdso_clock_gettime` |
| 0.02 | D | `<cb::channel::Receiver<client::Control> as cb::select::SelectHandle>::...` |
| 0.01 | D | `<parking_lot::raw_mutex::RawMutex>::unlock_slow` |
| 0.01 | S | `encode::encode_rows` |
| 0.01 | S | `<messages::ServerMsg as ser::Serialize>::serialize::<&mut pc::ser::ser...` |
| 0.01 | O | `__rustc::__rust_alloc` |
| 0.01 | L | `libc 0x00000000000be0e0` |
| 0.01 | D | `<cb::channel::Receiver<()> as cb::select::SelectHandle>::unregister` |
| 0.00 | O | `<session::Session>::run` |
| 0.00 | L | `libc 0x00000000000be119` |
| 0.00 | S | `<&mut pc::ser::serializer::Serializer<pc::ser::flavors::ExtendFlavor<a...` |
| 0.00 | D | `cb::select::run_select::{closure#0}` |

Client thread `drainbench-clie` (the drainbench client): 9 symbols, 0.05% of samples; top 9 (bucket in the second column):

| % | bucket | symbol |
|---:|:-:|---|
| 0.03 | C | `<row::EncodedRow as de::Deserialize>::deserialize::<&mut pc::de::deser...` |
| 0.01 | C | `<framing::FrameReader<jetty_drainbench::SharedStream>>::read_msg::<mes...` |
| 0.01 | C | `<alloc::string::String as de::Deserialize>::deserialize::<&mut pc::de:...` |
| 0.00 | L | `recv` |
| 0.00 | L | `libc 0x00000000000bc905` |
| 0.00 | L | `libc 0x00000000000bc8de` |
| 0.00 | C | `<pc::de::deserializer::SeqAccess<pc::de::flavors::Slice> as de::SeqAcc...` |
| 0.00 | C | `<framing::FrameReader<jetty_drainbench::SharedStream>>::fill` |
| 0.00 | O | `<&os::unix::net::stream::UnixStream as alloc::io::read::Read>::read` |

Other threads (symbols listed only where a row reaches 0.01%; the remaining rows are all 0.00%): `jetty-client-re` 9 symbols, 0.01% total, 1 at or above 0.01% (`<cb::flavors::array::Channel<client::Control>>::send` 0.01); `jetty-router` 20 symbols, 0.00% total, 0 at or above 0.01%; `jetty-drainbenc` 16 symbols, 0.00% total, 0 at or above 0.01%; `drainbench-serv` 5 symbols, 0.00% total, 0 at or above 0.01%; `jetty-accept` 5 symbols, 0.00% total, 0 at or above 0.01%; `jetty-pty-write` 2 symbols, 0.00% total, 0 at or above 0.01%.

`scrolling` (MAX_SECS=10)

| % | class | symbol |
|---:|:-:|---|
| 21.39 | P | `Term::scroll_up_relative` |
| 15.07 | K | `[k] 0000000000000000` |
| 12.25 | W | `TermState::feed` |
| 8.23 | L | `__vdso_clock_gettime` |
| 7.89 | W | `LineTracker::update` |
| 4.56 | P | `Row::reset::<Color>` |
| 4.55 | P | `Term as Handler>::input` |
| 4.12 | W | `jetty_pty::feed::Feeder::batch` |
| 3.35 | P | `Performer as Perform>::execute` |
| 2.22 | P | `Grid::scroll_up` |
| 1.85 | P | `Vec<Row>::resize_with` (grid storage) |
| 1.81 | O | `from_utf8` |
| 1.54 | L | `Timespec::sub_timespec` |
| 1.18 | L | libc `0xbc774` |
| 1.01 | O | `memchr_raw::find_avx2` |

By class (share of all samples, all threads, user side): P 38.9%, W 24.5%, D 0.3%, L 13.9%, S 0.8%, C 0.0%, K 15.1%, O 6.4% (rows sum to 100.0% after rounding).

Session thread `jetty-session-1`: 36 symbols, 1.19% of samples; top 15 (bucket in the second column):

| % | bucket | symbol |
|---:|:-:|---|
| 0.42 | S | `<encode::RawRow>::fill::<iter::adapters::map::Map<ops::range::Range<us...` |
| 0.18 | S | `<row::RowBuilder>::finish` |
| 0.13 | S | `<row::RowBuilder>::push_cell` |
| 0.08 | D | `thread::functions::park_timeout` |
| 0.06 | O | `__rustc::__rust_no_alloc_shim_is_unstable_v2` |
| 0.05 | D | `<cb::flavors::array::Channel<client::Control>>::start_recv` |
| 0.04 | D | `<cb::waker::SyncWaker>::register` |
| 0.03 | S | `<term::TermState>::take_damage` |
| 0.02 | D | `<cb::waker::SyncWaker>::unregister` |
| 0.02 | L | `libc 0x00000000000bc774` |
| 0.02 | D | `thread::functions::park` |
| 0.02 | D | `<cb::channel::Receiver<client::Outgoing> as cb::select::SelectHandle>:...` |
| 0.02 | D | `<cb::flavors::list::Channel<router::RouterMsg>>::start_recv` |
| 0.02 | D | `<cb::channel::Receiver<client::Control> as cb::select::SelectHandle>::...` |
| 0.01 | L | `libc 0x00000000000bd154` |

Client thread `drainbench-clie` (the drainbench client): 20 symbols, 0.09% of samples; top 15 (bucket in the second column):

| % | bucket | symbol |
|---:|:-:|---|
| 0.04 | C | `<row::Run as de::Deserialize>::deserialize::<&mut pc::de::deserializer...` |
| 0.01 | O | `__rustc::__rust_no_alloc_shim_is_unstable_v2` |
| 0.01 | L | `realloc` |
| 0.01 | L | `libc 0x00000000000bd156` |
| 0.01 | K | `0000000000000000` |
| 0.01 | O | `<&os::unix::net::stream::UnixStream as alloc::io::read::Read>::read` |
| 0.00 | C | `<messages::ClientMsg as ser::Serialize>::serialize::<&mut pc::ser::ser...` |
| 0.00 | L | `malloc` |
| 0.00 | L | `libc 0x00000000000bc754` |
| 0.00 | C | `<framing::FrameReader<jetty_drainbench::SharedStream>>::read_msg::<mes...` |
| 0.00 | L | `libc 0x00000000000bd5fa` |
| 0.00 | C | `framing::write_msg::<&interprocess::local_socket::stream::enum::Stream...` |
| 0.00 | O | `<&os::unix::net::stream::UnixStream as io::write::Write>::write` |
| 0.00 | L | `send` |
| 0.00 | C | `<row::EncodedRow as de::Deserialize>::deserialize::<&mut pc::de::deser...` |

Other threads (symbols listed only where a row reaches 0.01%; the remaining rows are all 0.00%): `jetty-drainbenc` 12 symbols, 0.02% total, 2 at or above 0.01% (`clock_nanosleep` 0.01, `0000000000000000` 0.01); `jetty-router` 24 symbols, 0.01% total, 1 at or above 0.01% (`<alloc::vec::Vec<jetty_core::ids::WindowId> as alloc::vec::spec_from_i...` 0.01); `jetty-client-re` 14 symbols, 0.01% total, 1 at or above 0.01% (`libc 0x00000000001b7d55` 0.01); `drainbench-serv` 12 symbols, 0.00% total, 0 at or above 0.01%; `jetty-accept` 4 symbols, 0.00% total, 0 at or above 0.01%; `jetty-pty-write` 6 symbols, 0.00% total, 0 at or above 0.01%.

L here includes `__vdso_clock_gettime` 8.23% and `Timespec::sub_timespec` 1.54% in the reader thread, likely `Instant::now` per read in the feed loop; no call graph at paranoid 2, so that attribution is unproven. K is 15.1%.

`scrolling_fullscreen` (MAX_SECS=10)

| % | class | symbol |
|---:|:-:|---|
| 39.87 | P | `Term as Handler>::input` |
| 11.98 | P | `Term::scroll_up_relative` |
| 9.55 | W | `TermState::feed` |
| 6.33 | K | `[k] 0000000000000000` |
| 4.66 | P | `Vec<Row>::resize_with` (grid storage) |
| 3.63 | L | `__vdso_clock_gettime` |
| 3.55 | W | `LineTracker::update` |
| 2.75 | L | libc `0xbc774` |
| 2.58 | P | `Row::reset::<Color>` |
| 1.95 | L | libc `0xbe119` |
| 1.62 | W | `Feeder::batch` |
| 1.31 | P | `Grid::scroll_up` |
| 1.24 | P | `Performer as Perform>::execute` |
| 1.15 | P | `drop_glue::<Row<Cell>>` |
| 0.89 | O | `from_utf8` |

By class (share of all samples, all threads, user side): P 63.4%, W 14.9%, D 0.3%, L 11.8%, S 0.3%, C 0.0%, K 6.3%, O 3.0% (rows sum to 100.1% after rounding).

Session thread `jetty-session-1`: 38 symbols, 0.63% of samples; top 15 (bucket in the second column):

| % | bucket | symbol |
|---:|:-:|---|
| 0.20 | S | `<encode::RawRow>::fill::<iter::adapters::map::Map<ops::range::Range<us...` |
| 0.09 | D | `<cb::flavors::array::Channel<()>>::start_recv` |
| 0.08 | S | `<row::RowBuilder>::push_cell` |
| 0.04 | D | `<cb::flavors::array::Channel<client::Control>>::start_recv` |
| 0.03 | S | `<row::RowBuilder>::finish` |
| 0.03 | L | `<time::Instant>::now` |
| 0.02 | D | `<cb::waker::SyncWaker>::register` |
| 0.02 | D | `<cb::channel::Receiver<client::Outgoing> as cb::select::SelectHandle>:...` |
| 0.02 | D | `<cb::waker::SyncWaker>::unregister` |
| 0.01 | D | `<damage::ClientDamage>::take_into` |
| 0.01 | S | `encode::encode_rows` |
| 0.01 | O | `__rustc::__rdl_realloc` |
| 0.01 | D | `thread::functions::park_timeout` |
| 0.01 | L | `libc 0x00000000000bc4c1` |
| 0.01 | D | `<parking_lot::raw_mutex::RawMutex>::unlock_slow` |

Client thread `drainbench-clie` (the drainbench client): 24 symbols, 0.05% of samples; top 15 (bucket in the second column):

| % | bucket | symbol |
|---:|:-:|---|
| 0.01 | O | `str::converts::from_utf8` |
| 0.01 | L | `malloc` |
| 0.01 | L | `libc 0x00000000000bd113` |
| 0.01 | C | `<row::EncodedRow as de::Deserialize>::deserialize::<&mut pc::de::deser...` |
| 0.01 | L | `libc 0x00000000000b6184` |
| 0.00 | L | `libc 0x00000000000be133` |
| 0.00 | O | `__rustc::__rust_alloc` |
| 0.00 | L | `send` |
| 0.00 | O | `<&os::unix::net::stream::UnixStream as io::write::Write>::write` |
| 0.00 | C | `<alloc::string::String as de::Deserialize>::deserialize::<&mut pc::de:...` |
| 0.00 | C | `<row::Run as de::Deserialize>::deserialize::<&mut pc::de::deserializer...` |
| 0.00 | L | `cfree` |
| 0.00 | C | `<<alloc::vec::Vec<_> as de::Deserialize>::deserialize::VecVisitor<row:...` |
| 0.00 | L | `libc 0x00000000000be119` |
| 0.00 | C | `<alloc::vec::Vec<row::EncodedRow> as de::Deserialize>::deserialize::<&...` |

Other threads (symbols listed only where a row reaches 0.01%; the remaining rows are all 0.00%): `jetty-drainbenc` 13 symbols, 0.01% total, 1 at or above 0.01% (`0000000000000000` 0.01); `jetty-client-re` 11 symbols, 0.01% total, 1 at or above 0.01% (`caps::validate_client_msg` 0.01); `jetty-router` 14 symbols, 0.01% total, 1 at or above 0.01% (`<router::Router>::run` 0.01); `jetty-pty-write` 3 symbols, 0.00% total, 0 at or above 0.01%; `drainbench-serv` 5 symbols, 0.00% total, 0 at or above 0.01%; `jetty-accept` 2 symbols, 0.00% total, 0 at or above 0.01%.

`dense_cells` (MAX_SECS=10)

| % | class | symbol |
|---:|:-:|---|
| 47.84 | W | `TermState::feed` |
| 21.14 | P | `Term as Handler>::terminal_attribute` |
| 10.50 | P | `vte::params::ParamsIter::next` |
| 6.02 | P | `Term as Handler>::input` |
| 3.36 | P | `vte::ansi::attrs_from_sgr_parameters` |
| 1.98 | P | `Parser<1024>::action_csi_dispatch` |
| 1.77 | P | `vte::ansi::parse_sgr_color` |
| 1.72 | O | `from_utf8` |
| 1.34 | P | `Map<ParamsIter, attrs_from_sgr_parameters>` |
| 0.97 | O | `memchr_raw::find_avx2` |
| 0.33 | O | `memchr packedpair::Finder::find_impl` |
| 0.25 | P | `Map<ParamsIter, attrs_from_sgr_parameters>` (2nd instance) |
| 0.22 | K | `[k] 0000000000000000` |
| 0.12 | L | `__vdso_clock_gettime` |
| 0.10 | L | `Timespec::sub_timespec` |

By class (share of all samples, all threads, user side): P 46.5%, W 47.9%, D 0.0%, L 1.6%, S 0.2%, C 0.4%, K 0.2%, O 3.2% (rows sum to 99.9% after rounding).

Session thread `jetty-session-1`: 78 symbols, 0.93% of samples; top 15 (bucket in the second column):

| % | bucket | symbol |
|---:|:-:|---|
| 0.15 | L | `libc 0x00000000000bc78d` |
| 0.15 | L | `libc 0x00000000000be119` |
| 0.08 | L | `libc 0x00000000000bc774` |
| 0.07 | L | `libc 0x00000000000be133` |
| 0.05 | S | `<encode::RawRow>::fill::<iter::adapters::map::Map<ops::range::Range<us...` |
| 0.05 | S | `<row::Run as ser::Serialize>::serialize::<&mut pc::ser::serializer::Se...` |
| 0.05 | O | `<alloc::string::String as clone::Clone>::clone` |
| 0.04 | S | `<&mut pc::ser::serializer::Serializer<pc::ser::flavors::ExtendFlavor<a...` |
| 0.03 | L | `libc 0x00000000000bccf6` |
| 0.02 | L | `libc 0x00000000001b7d00` |
| 0.02 | L | `cfree` |
| 0.02 | L | `libc 0x00000000000bc558` |
| 0.02 | S | `<row::RowBuilder>::push_cell` |
| 0.02 | L | `libc 0x00000000000bc851` |
| 0.02 | L | `malloc` |

Client thread `drainbench-clie` (the drainbench client): 42 symbols, 0.97% of samples; top 15 (bucket in the second column):

| % | bucket | symbol |
|---:|:-:|---|
| 0.21 | C | `<row::Run as de::Deserialize>::deserialize::<&mut pc::de::deserializer...` |
| 0.14 | L | `libc 0x00000000000bc774` |
| 0.12 | L | `libc 0x00000000000bc78d` |
| 0.11 | L | `libc 0x00000000000be119` |
| 0.08 | L | `libc 0x00000000000be133` |
| 0.08 | C | `<pc::de::deserializer::SeqAccess<pc::de::flavors::Slice> as de::SeqAcc...` |
| 0.06 | C | `<alloc::string::String as de::Deserialize>::deserialize::<&mut pc::de:...` |
| 0.05 | L | `malloc` |
| 0.03 | O | `str::converts::from_utf8` |
| 0.03 | C | `<<alloc::vec::Vec<_> as de::Deserialize>::deserialize::VecVisitor<row:...` |
| 0.01 | L | `libc 0x00000000000bcdb4` |
| 0.01 | L | `libc 0x00000000000bc8c7` |
| 0.01 | L | `libc 0x00000000000bd190` |
| 0.01 | L | `libc 0x00000000000be234` |
| 0.01 | L | `libc 0x00000000000be0e4` |

Other threads (symbols listed only where a row reaches 0.01%; the remaining rows are all 0.00%): `jetty-drainbenc` 17 symbols, 0.00% total, 0 at or above 0.01%; `jetty-client-re` 10 symbols, 0.00% total, 0 at or above 0.01%; `jetty-router` 23 symbols, 0.00% total, 0 at or above 0.01%; `jetty-pty-write` 3 symbols, 0.00% total, 0 at or above 0.01%; `drainbench-serv` 6 symbols, 0.00% total, 0 at or above 0.01%; `jetty-accept` 5 symbols, 0.00% total, 0 at or above 0.01%.

Notes. (1) `TermState::feed` self time (14.9% / 12.3% / 9.6% / 47.8%) very likely includes inlined `vte` parser code, so it is an upper bound on the wrapper; the criterion `term_state` / `bare` ratio below is the clean wrapper figure. (2) The `[k] 0000000000000000` samples are kernel-side samples the paranoid-2 recorder could not resolve. (3) Damage and wake (bucket D) is at most 0.3% of any run (all of it on the session thread; 0.0% for dense_cells); session, client and router threads together are under 2% of the reader's CPU in every case.

### Results: criterion baselines
Measured on the same tree as the headless baseline (`plan/v1-performance` on main ac14aa3), `cargo bench` with criterion defaults, one bench at a time after `preflight` passed (3rd try: load average 0.75 1.77 1.83, governor performance; `sqlservr` ~30% of one core in the background; two earlier tries refused on load from the preceding commit/build work, ALLOW_NOISY not set). Commands: `cargo bench -p jetty-term --bench pipeline`, `-p jetty-ui --bench grid_apply`, `-p jetty-render --bench prepare`; all exit 0. The render bench found a GPU adapter and ran. Values are criterion's median point estimate (`target/criterion/*/new/estimates.json`, not in the repo) with its 95% confidence interval; the throughput column is criterion's own point estimate for the ~1 MiB payload (its slope estimate, so it can differ from the median time by a percent or two).

| id | median | 95% CI | throughput |
|---|---:|---|---:|
| parse/scrolling/bare | 5.334 ms | 5.328-5.342 ms | 187.0 MiB/s |
| parse/scrolling/term_state | 6.348 ms | 6.337-6.353 ms | 157.6 MiB/s |
| parse/scrolling_fullscreen/bare | 5.791 ms | 5.735-5.875 ms | 171.3 MiB/s |
| parse/scrolling_fullscreen/term_state | 6.824 ms | 6.756-6.896 ms | 145.9 MiB/s |
| parse/dense_cells/bare | 3.397 ms | 3.393-3.402 ms | 305.2 MiB/s |
| parse/dense_cells/term_state | 3.666 ms | 3.642-3.700 ms | 281.9 MiB/s |
| parse/text/bare | 5.859 ms | 5.782-5.918 ms | 167.8 MiB/s |
| parse/text/term_state | 6.921 ms | 6.817-7.088 ms | 142.4 MiB/s |
| update/full_103x28 | 94.66 us | 94.58-94.74 us | |
| update/full_200x50 | 326.17 us | 325.99-326.40 us | |
| frame/full_200x50 | 51.20 us | 51.14-51.34 us | |
| select/text_between_10k_x_200 | 9.163 ms | 9.113-9.209 ms | |
| select/text_between_abs_10k_x_200 | 9.201 ms | 9.150-9.251 ms | |
| apply/full_200x50 | 45.74 us | 45.62-45.83 us | |
| apply/one_row_200x50 | 891.4 ns | 890.7-893.3 ns | |
| apply/full_200x50_with_selection | 52.14 us | 52.02-52.22 us | |
| prepare/full_200x50 | 340.18 us | 339.19-340.67 us | |
| prepare/one_row_200x50 | 7.254 us | 7.230-7.298 us | |

**Wrapper overhead** per case = `term_state / bare - 1` (event swap, OSC scan and line tracking together, medians): scrolling +19.0%, scrolling_fullscreen +17.8%, dense_cells +7.9%, text +18.1%; range 7.9% to 19.0%.

**Select All lock hold** = the larger of the two select ids: `text_between_abs_10k_x_200`, 9.20 ms (the other is 9.16 ms; the two paths are within 0.5% of each other, so Task 7's budget input is about 9.2 ms for 10,000 history lines at 200x50).

Wide intervals worth knowing: `parse/scrolling_fullscreen/bare` and `parse/text/*` have CIs 1.5-4% wide (criterion flagged outliers); every other id is within 1%.

### Results: baseline (windowed)
_Task 4._

### Decisions after the baseline
_Task 4, Step 6._

### Results: server-core candidates
_Task 5 ledger: candidate, evidence, A/B medians and ranges, verdict._

### Results: closing gate
_Task 12._

## Rulings ledger
_Deviations from this plan, with the reason and the cost if wrong._
- Task 0: base main ac14aa3 contains the fixes plan (ADR-0015) and the shell-integration plan (ADR-0016); `crates/jetty-protocol/src/lib.rs:37 pub const PROTO_VERSION: u32 = 5;` — this plan keeps 5. Task 12's ADR takes the next free number (0017 at this writing).
- Baselines (Tasks 1, 2, 4) were measured after rebasing onto main with the shell-integration plan landed, not before it: Tasks 5-10 compare against this tree, and its OSC 133 scan is on the parse path — cost if wrong: none; a pre-shell-integration figure is in no comparison.
- Task 2: the dense_cells payload is the vtebench script's verbatim, including its background index reaching 355 (outside 256 colours) (`crates/jetty-term/benches/pipeline.rs`: `bg = 255 - index % 156 + 100`, max 355 at index 0): the bench feeds the parser what vtebench sends — cost if wrong: none for ratios.
- Task 1: bench-headless.sh prints per-case min/max sample ranges; Task 5's acceptance rule ("A and B sample ranges not overlapping") reads them.
- Landed in two steps (Tasks 0-3 and baselines at `fccc12f`; Task 6 later), not once after Task 12: owner instruction ("land this
  work") and then the owner's 2026-12-07 pause — cost if wrong: none, each landing ran the gate.
- Task 5 deferred: every candidate is kept or reverted by a quiet-machine A/B, and none was available.
- Task 7 Step 5 decided from Task 2: Select All lock hold 9.20 ms ≤ 16.7 ms, so no chunking.
- Task 6: the slow-store test proves responsiveness structurally (the reply arrives while the store is blocked), with no
  wall-clock bound, because this machine often runs at high load.
