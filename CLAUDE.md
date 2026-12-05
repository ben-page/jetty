# Jetty — agent-aware terminal emulator

A lightweight Rust GUI terminal (Linux first, then Windows, then macOS) focused on running and supervising coding agents. It's built as a background server that owns the PTYs, plus egui client windows.

## Read before writing code
1. `docs/engineering/standards.md`: **binding** architecture, Rust, testing, docs and git rules.
2. `docs/adr/`: accepted architectural decisions. Don't contradict one; supersede it with a new ADR if needed.
3. `docs/superpowers/specs/2026-12-04-agent-terminal-design.md`: what we're building.
4. `docs/superpowers/plans/`: the current plan and its checkboxes.

## Non-negotiables (summary; details in standards.md)
- Dependencies point inward. `core` is pure (no I/O, threads, OS, GUI or serde), and binaries in `apps/*` are the only composition roots.
- New agents, context providers and platforms are added as trait impls, never as scattered `match` arms or `#[cfg]` in core logic.
- Use thiserror in libraries; anyhow only in `apps/*` and tests. No `unwrap`/`expect` outside tests except documented invariants.
- Nothing blocks the PTY read loop or the render loop. No per-cell or per-frame allocations on hot paths.
- TDD; `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and `cargo deny check` pass before every commit.
- Use the domain vocabulary from ADR-0006 (window, workspace, tab, terminal, session, context) in code, UI and docs.
- Any decision that's expensive to reverse gets an ADR (`docs/adr/0000-template.md`). Check the open decisions in standards.md §8.
- Conventional Commits, scoped by crate. One branch per plan.

## Status
- v0 performance spike: done and merged (`spike/`, throwaway; exempt from layout rules, see standards.md §7). Results: `docs/superpowers/spike/2026-12-v0-results.md`, ADR-0009.
- In progress (parallel worktrees):
  - `plan/latency-probe` in `.worktrees/latency-probe`: a Wayland latency probe and gate (Typometer doesn't work on Plasma Wayland).
  - `plan/server-core` in `.worktrees/server-core`: the v1 slice design and Plan A (usable slice). Plan B (performance) follows.
- ADR numbers: a plan's ADRs take the next free number **at merge time**.
- v1 crates: not started; the layout is in standards.md §1.2.
