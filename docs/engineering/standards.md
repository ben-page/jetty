# Engineering Standards

Status: Draft for owner review (2026-12-05)

This document is binding for every session that writes code in this repo. If a rule needs to change, change it here in the same commit as the code that needs the change, and record the reason in an ADR (`docs/adr/`). Never drift from a rule silently.

Sources of truth, in order:
1. The design spec: `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` (what to build).
2. ADRs: `docs/adr/` (why the architecture is the way it is).
3. This document (how code is written and organized).
4. The plans in flight: `docs/superpowers/plans/` (the order things are built in). A landed plan retires into this document, `docs/engineering/`, the ADRs and issues.

---

## 1. Architecture rules

### 1.1 Layering (ports and adapters)

```
            ┌───────────────────────── binaries (composition roots) ─────────────────────────┐
            │  apps/server (main.rs)              apps/client (main.rs)                       │
            └───────────────┬──────────────────────────────────────┬─────────────────────────┘
                            │ wires concrete adapters into          │
┌───────────────────────────▼──────────────┐   ┌──────────────────▼──────────────────────────┐
│ server-side adapters                     │   │ client-side adapters                         │
│ pty · term · agents · context · persist  │   │ ui (egui) · render (wgpu) · platform-ui      │
└───────────────┬──────────────────────────┘   └──────────────────┬──────────────────────────┘
                │ implement traits defined in                       │
┌───────────────▼──────────────────────────────────────────────────▼──────────────────────────┐
│ core: domain model + ports (traits). Pure Rust, no I/O, no threads, no OS, no GUI, no serde. │
└──────────────────────────────────────────────────────────────────────────────────────────────┘
        protocol (wire types) and config (a schema half, and an I/O half for the file) are leaf crates shared by both sides;
        persist adapts both sides (SessionStore for the server, ClientStateStore for the client)
```

- **Dependencies point inward.** `core` depends on no other workspace crate. Adapters depend on `core`. Binaries depend on everything and contain only wiring.
- **`core` is pure.** It holds the workspace/tab/terminal/session model, the status state machine, lifecycle rules and context types. It does no I/O and spawns no threads. Behavior is tested with plain unit tests, with no PTYs or windows.
- **Ports are traits defined in `core`** (e.g. `AgentAdapter`, `ContextProvider`, `SessionStore`, `ClientStateStore`). Concrete implementations live in adapter crates. Time is not a port: core reads no clock and takes the moment as an argument (`now`); the server reads the clock once per loop iteration. This is how new agents, context providers and (v3) plugins get added without touching existing code.
- **The UI never touches PTYs, git or the filesystem.** It talks to the server through `protocol` only.
- **OS-specific code lives only in `platform` crates** (or behind `#[cfg]` inside `pty`), each behind a trait. No `#[cfg(target_os)]` in `core`, `protocol`, `agents` or `ui` logic.

### 1.2 Target workspace layout (v1)

```
Cargo.toml                 # [workspace], [workspace.dependencies], [workspace.lints]
rust-toolchain.toml        # pinned stable toolchain
deny.toml                  # cargo-deny: licenses, advisories, duplicates
crates/
  core/        # domain model, state machines, ports (traits). No I/O.
  protocol/    # client↔server wire types, versioning, framing
  config/      # schema half, shared by both sides: settings (TOML), validation, keys, profiles, schemes, catalogue, the pure edit; io half: the file's load, watch and write
  vt/          # jetty-vt: the VT engine (parser, grid, modes, replies, input encoding, search). Pure; no Jetty crate.
  term/        # adapts jetty-vt to Jetty: engine policy (identity, replies), event policy (OSC 7, 133/633, 7501, 9/99/777), wire rows
  pty/         # PTY spawning/IO behind a trait (portable-pty)
  agents/      # AgentAdapter impls: osc7501 generic, claude_code, and the agent host thread
  context/     # ContextProvider impls: git
  dbus/        # our own D-Bus client (SASL, wire format, connection) with Notifications, StatusNotifierItem, dbusmenu and the settings portal; no OS code, no unsafe
  persist/     # the store port impls, as versioned JSON files: recently closed, agent consent, client state
  server/      # server orchestration (lib): event loop, client registry, flow control
  render/      # wgpu terminal grid renderer, glyph atlas, shaping
  tray/        # the tray helper's decisions and service loop (notification policy, tray menu, badge); depends on dbus; the server never links it
  ui/          # egui chrome: tabs, panes, menus, palette, Overview, activity panel
  platform/    # OS integration behind traits: IPC transport, process cwd, Wayland session: activation and the key tap (feature wayland), desktop settings (feature desktop-settings)
apps/
  server/      # thin main: parse args, build adapters, run server
  client/      # thin main: parse args, build adapters, run UI
  tray/        # thin main of the tray helper (binary jetty-tray; the name is part of the server's contract, ADR-0021)
tools/         # dev binaries (benchmarks, latency probe); composition roots like apps/*, never shipped
tests/         # cross-crate end-to-end tests (spawn real server + headless client)
```

`jetty-term`'s API is written in wire types (`Pos`, `PosRange`, rows) on purpose: `jetty-server`, its main consumer, forwards to the wire; `jetty-pty` uses only its wire-free parts (ADR-0020).

`jetty-server` never depends on `jetty-dbus` or `jetty-tray` (check: `cargo tree -p jetty-server -e all | grep -c jetty-dbus` prints 0). `apps/tray` depends on both; the windows read the desktop's settings through `jetty-dbus` only via `jetty-platform`'s feature `desktop-settings`, which only `jetty-ui` enables (ADR-0021, amended for #353).

**Tools** (`tools/*`) sit outside the layering in §1.1: no product crate depends on a tool, and a tool may use any crate. A tool's `src/main.rs` is a composition root with the `apps/*` allowances: `anyhow`, `println!`/`eprintln!` for output, and construction of the concrete adapters. A tool with a library (`src/lib.rs`, e.g. `jetty-latency-probe`) keeps its logic and tests there, and that library follows §2 in full (typed errors with `thiserror`, no `println!`, rustdoc, lints). An app's library target may hold composition that a tool also runs, so the tool times what ships: `apps/server/src/lib.rs` composes the server's services for both `jetty-server` and `jetty-drainbench --services`. A tool whose dependencies the gate must not carry (another project's engine, a git source) sits under `tools/` but in the root `exclude` list, with its own lockfile and a check script run by hand: `tools/vt-reference` and `scripts/check-vt-reference.sh` (ADR-0031).

Crate names use the project prefix `jetty-` (for example `jetty-core`). The crate directories carry the prefix too: `crates/jetty-core`, `crates/jetty-server`, and so on (the short names above are the crate roles). The app id is `jetty` (ADR-0010).

A new crate needs a reason that its neighbors can't absorb. Prefer a module inside an existing crate.

### 1.3 SOLID, applied to Rust

- **Single responsibility:**
  - One reason to change per module.
  - A file over ~400 lines, or a function over ~60, gets reviewed for a split.
  - A type that both decides *and* does I/O gets split: the decision goes in `core`, the I/O in an adapter.
- **Open/closed:**
  - Variation by agent, provider or platform goes through a trait object or generic, not through `match` arms spread across the codebase.
  - Adding an agent means adding a new `impl AgentAdapter` and registering it at the composition root. Nothing else changes.
- **Liskov:**
  - Every port trait documents its contract: errors, ordering, blocking behavior, and threads.
  - Every trait with more than one impl has a **shared conformance test suite** (a generic `fn conformance<T: Trait>()`) that each impl runs.
- **Interface segregation:**
  - Small traits.
  - A consumer depends on the narrowest trait that does its job. For example, the Overview reads a `StatusSource`, not the whole server.
- **Dependency inversion:**
  - High-level policy (`core`, `server`) depends on traits.
  - Construction happens only in `apps/*` and `tools/*` binaries (composition roots, see §1.2).
  - No global singletons. No `lazy_static` or `OnceLock` holding app state.

### 1.4 Concurrency and the hot path

- The PTY read → parse → damage path and the render path are **hot**:
  - No allocation per cell or per frame in steady state.
  - No locks held across I/O.
  - No blocking calls into agents, context or plugins.
- PTY input is written on its own thread, never on the thread that drains PTY output (deadlock found in the v0 spike).
- Cross-thread communication uses channels (`crossbeam-channel`), not shared mutable state. Where shared state is unavoidable, keep it behind one owner type with a narrow API.
- Agent, context and plugin work runs off the hot path. It reaches the server event loop as messages, and has time limits.
- The PTY reader's only agent-related work is one relaxed atomic increment per batch (the output-activity counter).
- No async runtime: the server uses threads and channels (ADR-0011, provisional number).

### 1.5 Security of the local server
- The server can type into every shell the user owns, so its IPC endpoint counts as a credential.
- Unix sockets go in a per-user directory (`$XDG_RUNTIME_DIR`, mode 0700). Windows named pipes get an ACL restricted to the current user.
- **Every** accepted connection checks the peer's user ID (`SO_PEERCRED` / pipe client token) and is rejected unless it matches the server's own.
- Clients verify the **server's** peer user ID too, so a squatted socket name can't capture keystrokes.
- Every size or length from the peer (frame length, grid dimensions) is capped before it's used for an allocation.
- Handshakes run off the accept loop and have a timeout, so a silent or slow client can never block other clients.
- Never log terminal input or output content at levels above `trace`.

## 2. Rust practices

- **Edition 2024.** The toolchain is pinned in `rust-toolchain.toml`, and `rust-version` is set in the workspace.
- **Errors:**
  - Library crates define typed errors with `thiserror` (one `Error` enum per crate, or per module if large).
  - `anyhow` is allowed **only** in `apps/*`, `tools/*` and tests.
  - Errors carry context (which terminal, which path).
  - Never `Box<dyn Error>` in public library APIs.
- **Panics:**
  - No `unwrap()` or `expect()` in non-test code, except for true invariants. Those use `expect("why this cannot fail")`.
  - No `panic!` for recoverable conditions.
  - A panic in one terminal must not take down the server. Isolate per-terminal work and log it.
- **`unsafe`:**
  - `#![forbid(unsafe_code)]` in every crate except where it's needed (likely only `platform`).
  - Every `unsafe` block gets a `// SAFETY:` comment.
- **Types:**
  - Newtypes for IDs (`TerminalId`, `TabId`, `WorkspaceId`, `WindowId`, `AgentSessionId`), never bare `u64` or `String`. Time has types too: a moment is `UnixSeconds`, a time since server start is a `Duration`.
  - Enums over booleans for states.
  - `#[non_exhaustive]` on public enums and structs in `protocol` and `config`.
  - Make invalid states unrepresentable where cheap.
- **Visibility:** default to private, `pub(crate)` next, and `pub` only for the crate's API. Each crate's `lib.rs` is a short, curated list of re-exports.
- **Logging:** `tracing` everywhere, using spans per terminal and per client. No `println!` or `eprintln!` outside `apps/*` argument handling and tool binaries (`tools/*/src/main.rs`, which print their results).
- **Unsafe:** `unsafe_code` is forbidden workspace-wide. `jetty-platform` is the only crate allowed `unsafe`: it has a crate-local `unsafe_code = "deny"` and an item-level `#[allow(unsafe_code)]` with a `// SAFETY:` comment on each block.
- **Serde:** only in `protocol`, `config`, `persist` and `jetty-agents`, which parses agents' JSON formats, and in `tools/*`, which never ship (for example `vt-diff` loading its TOML corpus). `core` types are converted at the boundary, so wire and file formats can evolve without rippling into the domain.
- **Store files** carry a `version`. A change to a store's format bumps it and adds one migrate step from the version before; a store never writes over a file from a newer version (`StoreError::Newer`). One server holds a state folder at a time (`state.lock`).
- **License:** `MIT OR Apache-2.0` (ADR-0008). Set `license.workspace = true` in every crate. Copyleft dependencies are forbidden, and `deny.toml` holds the allowlist.
- **Dependencies:**
  - Declare them in `[workspace.dependencies]`; crates use `dep.workspace = true`.
  - Every new dependency is justified in its commit message, covering why, its size, and its maintenance status.
  - Prefer small, maintained crates.
  - `cargo deny check` must pass.
  - Don't use `bincode` 3.x.
- **Formatting and lints:**
  - `cargo fmt` with the default config.
  - `[workspace.lints]` enables `clippy::pedantic` as warn, with a short, commented allow list. Also `clippy::unwrap_used`, `clippy::expect_used` (allowed in tests) and `missing_docs` on library crates.
  - CI and pre-commit run `cargo clippy --workspace --all-targets -- -D warnings`.

## 3. Testing

- **TDD:** write the failing test first (see the plans).
- **Unit tests** go in-module (`#[cfg(test)] mod tests`). `core` should reach high coverage with unit tests alone.
  - When the tests outweigh the code, move them to a child file: `#[cfg(test)] mod tests;` loading `<module>/tests.rs` (for a `mod.rs` module, a sibling `tests.rs`). They keep private access through `use super::*`.
  - Splitting a file too large to work in means splitting the code by responsibility first; moving its tests out alone doesn't count as the split.
- **Integration tests** go in each crate's `tests/`. End-to-end tests (a real server plus a headless client over a real socket) go in the root `tests/`.
- **Conformance suites** cover every multi-impl trait (§1.3).
- **Snapshot tests** (`insta`) cover text-level screen state and Overview/tree models. Never pixel snapshots in CI.
- **Benchmarks** (`criterion`) cover hot paths: parse, damage→update, grid apply, and instance building. A regression of more than 10% on a hot-path bench needs a written justification in the commit.
- **Quiet-machine gates:** the three windowed gates (throughput, idle and memory, latency) run through `scripts/release-gate.sh`: in a performance plan's closing session, before it merges (§6), and before every release ([releasing](../rules/process/releasing.md)). They need a graphical Wayland session, so they aren't in CI (ADR-0013).
  - The latency gate runs with `LATENCY_TARGET=jetty`; that preset runs the release server and client in a private XDG environment, so it never touches a running Jetty. The default of `perf-latency.sh` stays `spike` (ADR-0013 names it).
  - `REFRESH_HZ` is the monitor's refresh rate (one frame is the threshold); `release-gate.sh` requires it, and the probe warns if it differs from the capture's negotiated rate.
- **Ignored tests:** the GPU (`jetty-render`) and real-daemon D-Bus (`jetty-dbus`) tests are `#[ignore]`d, so the gate skips them. The owner runs `scripts/check-ignored.sh` before a release and in any plan that touches the wgpu path or `jetty-dbus`; it fails when a set fails or runs no tests.
- **A test that lacks what it needs never prints and returns:** it fails, naming what is missing. It is `#[ignore = "needs X"]` only where the gate cannot be expected to have X (a GPU, a font not in `crates/jetty-render/testdata/fonts/`), and then fails when run with `--ignored` without X.
- Tests are deterministic: no sleeps for synchronization (use channels and timeouts), and time comes in as an argument (`now`), so a test chooses it.

## 4. Documentation

- Every public item in library crates has rustdoc (`missing_docs` enforced). Every crate's `lib.rs` opens with a module doc that explains its role and what it must not depend on.
- **ADRs** live in `docs/adr/NNNN-kebab-title.md`, using the template in `docs/adr/0000-template.md`.
  - Write one for any decision that's expensive to reverse, or that a future session might reasonably second-guess.
  - ADRs are never edited after acceptance, except their status line. To change one, write a new ADR that supersedes it.
- Specs and plans live under `docs/superpowers/` while their work is in flight. When code deliberately deviates from a plan, note it in the plan. Code and live docs never cite a plan's ids (`D12`, `R22`, `Task 9`): they state the rule or an ADR number (`docs/rules/process/specs-and-plans.md`, "Retiring").
- **Settings catalogue.** A new single-value setting is one entry in `jetty_config::entries` (`catalogue.rs`) and one row in `docs/user/settings.md`'s table for its section; a list or map (`font.fallbacks`, `shell`, `[keys]`, `[[profiles]]`) gets no entry (the dialog points to the file) but is still documented in the guide.
  - The Settings dialog renders from the catalogue: no hand-written page or per-key widget code.
  - The catalogue tests read each entry's default, range and table from the guide's tables (`include_str!`), so the guide and the loader cannot drift. Keep those tables' shape (`| \`key\` | default | range |` under a `` ## `[table]` `` heading).
  - Rejected: generating the catalogue from a schema (`schemars`): a new dependency that still needs every label written and fights the loader's cross-field checks.

## 5. Git and workflow

- `main` is always green: builds, tests, clippy, fmt and deny all pass.
- One branch per plan (`plan/<short-name>`), merged when its plan is complete and reviewed.
- Commits are small and focused, using Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `chore:`, `perf:`). Scope is the crate name, e.g. `feat(agents): parse OSC 7501 state`.
- Never commit secrets, local settings or `target/`.

## 6. Performance discipline

- The windowed gates of the product spec §6 (`scripts/release-gate.sh`) are requirements, not aspirations. They are met by **dedicated performance plans**, which run the hot-path benches and the windowed gates and close the gaps they find. A performance plan accepts or rejects a change with `scripts/bench-ab.sh` (headless A/B; "slower" is a B/A median above 1.10 with B's min above A's max, "faster" a median below 0.90 with B's max below A's min, anything else "no measurable change"). A verdict needs a noise floor: first run `scripts/bench-ab.sh HEAD` (identical binaries) with the same `CASES` and `ROUNDS` and record the load average; if that A/A run reads "slower" or "faster", the machine is too noisy for a verdict.
- **Feature plans** run the normal gate (`scripts/check.sh`) only: no benches, latency runs or windowed gates. They still follow the design rules, which are cheap now and expensive to retrofit: nothing blocks a PTY read loop or the render loop, no per-cell or per-frame allocation on hot paths, slow work (I/O, subprocesses, parsing large files) off those loops. A cost a feature plan suspects but doesn't measure becomes a `perf` issue for the next performance plan.
- Measure before optimizing. Profile with `perf` or `cargo flamegraph`, and record results in the commit or the plan.

## 7. Spike exemption

`spike/` (v0) is throwaway, and is exempt from §1 (layout and layering), §4 (docs) and the lint strictness in §2. It still uses `cargo fmt`, typed errors where cheap, and no `unwrap` on I/O paths. Nothing is copied from `spike/` into `crates/` without being rewritten to these standards.

## 8. Open decisions (each needs an ADR before the code that depends on it)

- ~~Async runtime in the server~~ Settled: threads and channels, no tokio (ADR-0011; provisional number, finalised at merge).
- ~~Wire message shape and postcard~~ Settled: feedback-tuned push protocol, postcard kept (ADR-0012; provisional number). The IPC crate is settled: `interprocess` (ADR-0009).
- ~~Toolkit confirmation for typing latency~~: resolved 2026-12-06. The latency gate passed (ADR-0009, ADR-0013; numbers in `docs/superpowers/spike/2026-12-v0-results.md`).
