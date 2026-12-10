# Architectural Review Fixes: Roadmap

The architectural review of 2026-12-09 filed 64 issues, #189 to #252. This roadmap assigns every one of them to a
plan, orders the plans, and states what each must show before it lands. The issues are the spec: each holds the
evidence, the failure and a direction. Read an issue with `gh issue view <n>`.

Every plan is a file beside this one: 01 to 12 as `2026-12-09-review-NN-<name>.md`, 13 to 19 as
`2026-12-10-review-NN-<name>.md`. Plans 13 to 19 were written after wave 1 landed and before their own predecessors
did, so each opens with a pre-flight task that stops unless its predecessors are on `main` and re-locates what its
tasks name (`docs/rules/process/specs-and-plans.md`: a claim about the code is a finding to verify before acting).

## Waves

| Wave | Plans | Runs | Why this order |
|---|---|---|---|
| 0 | 01 gate | alone, first | Every later branch lands through `scripts/land.sh`, which can skip the gate today (#190). |
| 1 | 02 to 11 | in parallel, one session and worktree each | Bug fixes and self-contained clean-ups, split by crate so branches rarely touch the same file. |
| 2 | 13 wire boundary, then 14 platform seam, 15 server structure, 16 ui commands | 13 alone; then 14, 15 and 16 in parallel | Cross-crate restructurings. They start from the code wave 1 leaves. 13 changes the wire once for everyone. |
| 3 | 17 ui app split, then 18 ui overview | in sequence | Both rewrite `jetty-ui`'s shell; 17 follows 16 because commands move first, and 15 because it keeps 15's end-to-end crate compiling. |
| last | 12 docs | alone | It describes what shipped and retires finished plans. |
| perf | 19 perf | in up to three parts: A waits for none of 13 to 18, B for 13 to 15, C for 17 and 18 | Fix plans run `scripts/check.sh` only; costs marked NOT MEASURED are measured there. |

## Plans

| # | Plan file | Worktree | Issues | Lands after |
|---|---|---|---|---|
| 01 | `2026-12-09-review-01-gate.md` | `fix-gate` | #190, #191, #194, #196 (gate, build, scripts) | nothing |
| 02 | `2026-12-09-review-02-tools.md` | `fix-tools` | #241, #242, #243, #244, #245 | 01 |
| 03 | `2026-12-09-review-03-core-persist.md` | `fix-core-persist` | #197, #201, #202, #203 (core, persist), #196 (store conformance) | 01 |
| 04 | `2026-12-09-review-04-agents-context.md` | `fix-agents-context` | #205, #206, #207, #208, #209, #211 (agents, context) | 01 |
| 05 | `2026-12-09-review-05-config.md` | `fix-config` | #204, #210, #211 (config) | 01 |
| 06 | `2026-12-09-review-06-vt.md` | `fix-vt` | #228, #252, #248 (regex size limit) | 01 |
| 07 | `2026-12-09-review-07-pty-term.md` | `fix-pty-term` | #227, #237 (term, pty), #238, #240 | 01 |
| 08 | `2026-12-09-review-08-server.md` | `fix-server` | #247, #248 (queries off the router), #237 (router), #250 | 01 |
| 09 | `2026-12-09-review-09-tray-dbus.md` | `fix-tray-dbus` | #232, #233, #234, #235, #236 | 01 |
| 10 | `2026-12-09-review-10-render.md` | `fix-render` | #222, #223, #226 | 01 |
| 11 | `2026-12-09-review-11-ui-bugs.md` | `fix-ui-bugs` | #216, #220, #221, #230, #213 (two bugs), bug bullets of #218, #219, #229, #231 | 01 |
| 12 | `2026-12-09-review-12-docs.md` | `review-docs` | #192, #193, #195, #196 (docs, process) | every other plan |
| 13 | `2026-12-10-review-13-wire-boundary.md` | `wire-boundary` | #198, #199, #200, #203 (protocol), #196 (protocol clients), #216 (wire half), #125, #123, #285, the wire items of #229, #240 and #250 | 03, 08, 11 |
| 14 | `2026-12-10-review-14-platform-seam.md` | `platform-seam` | #239 (platform half), #189, #225, #349, #186, #295, #126 (bullets 1 and 4), #219 (activation token), #211 (one context bullet), #306 (two bullets), #196 (two socket test sleeps) | 04, 05, 07, 13 |
| 15 | `2026-12-10-review-15-server-structure.md` | `server-structure` | #249, #246, #239 (`jetty-pty` ports), #196 (server sleeps), #269, #341 (two items), #187 (server half), #306 (scripted source); shows #169, #151 and #342 fixed | 08, 13 |
| 16 | `2026-12-10-review-16-ui-commands.md` | `ui-commands` | #215, #218 (menus), #130, #88, #87, #168, #175 | 11, 13 |
| 17 | `2026-12-10-review-17-ui-app-split.md` | `ui-app-split` | #212, #213 (restructuring), #214, structural bullets of #219, #229, #231, #140 (`conn.rs`), #187 (ui half), #158, #196 (ui sleeps), #348 (item 1) | 13, 15, 16, the keypad plan (#331) |
| 18 | `2026-12-10-review-18-ui-overview.md` | `ui-overview` | #217, #218 (Overview), #318, #184, #180, #161 (the shared field), #122 (three bullets) | 17 |
| 19 | `2026-12-10-review-19-perf.md` | `perf-review` | #224, #251, #282, #292, the perf bullets of #203, #218, #219, #226, #228, #231, #240, #250, #131 (preview) and #243, #310 (owner-run check), the first real release-gate run | part A: nothing; B: 13, 14, 15; C: 17, 18 |

An issue split between plans closes when its last plan lands. The plan that lands first comments on the issue with
what is left and for whom.

## Landing gates

These bind whoever lands a plan, and any script that runs plans unattended must encode them as hard conditions.

- **Plan 01 lands before any other branch of this roadmap.** Until it does, land nothing with more than about 100
  changed files without checking that the gate ran (the landing prints `land: gate:`; `land: docs only, no gate` on
  a code branch is #190).
- **A plan lands only with its own closing task done:** rebased onto `main`, `scripts/check.sh` green with counts
  recorded, the ledger of rulings reported.
- **Plan 13 lands alone:** no other branch of this roadmap is rebased or landed between its last rebase and its
  landing, because it touches every crate that matches on wire types.
- **Plans 14 to 18 run only after the plans in their "Lands after" column have landed.** Their Task 0 checks it and
  stops otherwise.
- **Plan 12 is executed last.** It may be written at any time.
- **Plan 19's items are accepted or rejected with `scripts/bench-ab.sh`** and the noise-floor run that standards §6
  requires. Nothing in plan 19 lands on a "should be faster" argument. Each of its parts lands only after an
  owner-run `scripts/release-gate.sh` reads PASS (standards §3).

## Where wave 1 plans touch the same files

Wave 1 runs in parallel. These are the known overlaps; each plan keeps to its side.

| Files | Plans | Rule |
|---|---|---|
| `crates/jetty-core/src/ports.rs` | 03 (store traits), 04 (context port) | Each edits only its own traits. |
| `crates/jetty-vt` | 06 (everything else), 07 (synchronized-update state and its two call sites) | 07 touches only `state/sync.rs` and the sync code in `terminal.rs`. |
| `crates/jetty-server/src/session.rs` | 07 (the `take_damage(now)` call sites), 08 (the snapshot guard) | Whoever lands second rebases and re-reads `snapshot`. |
| `use jetty_core::<module>::…` lines in other crates | 03 (its last task makes core's modules private), 04 | 03's last task runs after 04 has landed, or moves to plan 13. |
| #237 | 07 (bounds events per feed in `jetty-term` and `jetty-pty`), 08 (coalesces at the server's sink) | Independent halves; either may land first. |
| `crates/jetty-server/tests/` | 08, 09 (moves one tray test in as a new file) | 09 adds a file and edits nothing else. |
| `tools/vt-diff` | 02 (restructures it), 06 (adds corpus cases) | 06 touches only `corpus/`. Whoever lands second rebases the corpus paths. |
| `tools/jetty-drainbench/src/main.rs` | 02 (owns it), 04 (adds the shared Claude config function elsewhere) | 04 does not edit the bench. |
| `scripts/check.sh` | 01 (owns it), 02, 09 | 02 and 09 edit it only where their plan says, after 01 has landed. |
| `apps/*/src/main.rs` | 04 (hook client), 05 (`load` callers), 08 (log rotation), 10 (client loose ends) | Small, separate functions; rebase and re-read. |

## Where plans 13 to 19 touch the same files

| Files | Plans | Rule |
|---|---|---|
| `crates/jetty-ui/src/conn.rs`, `handoff.rs` | 13 (the handshake), 14 (`connect_trusted_at`), 17 (the `Connection` cut) | In that order; each rebases and re-reads. |
| `crates/jetty-pty/src/io.rs` | 14 (renames the wait helpers), 15 (the terminal seam) | Whoever lands second rebases and re-reads. |
| `apps/server/src/main.rs`, `tools/jetty-drainbench` | 14, 15 | 15 edits only the `ServerConfig`, `SpawnSpec` and `TerminalIo` call sites. |
| `crates/jetty-ui/src/app/raise.rs` and the activation file | 14, the keypad plan (#331) | 14's Task 0 finds out which landed first and adapts its Task 7. |
| `crates/jetty-ui/src/app/keys.rs`, `input_router.rs` | 16 (`run_action`, `dispatch`), 17 (`Key` paired with its `Text`), the keypad plan | The keypad plan lands before 17. |
| `tests/e2e` (`jetty-e2e`) | 15 (creates it), 17 | 17 builds it before every commit that changes `Connection`. |
| `OverviewState::key` and its key test | 16 (adds `every_listed_overview_key_does_something`), 18 (changes the signature) | 18 updates the test's call. |

## Names plans 13 to 19 share

| Name | Defined by | Used by |
|---|---|---|
| `ClientMsg::Sync { id }`, `ServerMsg::Synced { id }`: sent after the router handled every earlier message of that connection and queued what they caused; nothing about PTY output | 13 | 15, 17 |
| `SelectTab { tab: TabId }`, `MoveTab { tab: TabId, to: u32 }` | 13 | 16 |
| `jetty_protocol::handshake::client_handshake` (message level) | 13 | 17, `jetty-tray` |
| `jetty_protocol::convert` (core and wire values; engine values stay in `jetty-term/src/wire.rs`) | 13 | 15, 17, 18 |
| `jetty_platform::replace_file(path, bytes, &ReplaceOptions)`, `jetty_platform::launch` | 14 | 17 (optional) |
| `jetty_pty::SharedTerm`, `jetty_pty::testing::{ScriptedSpawner, ScriptedTerminal}`, `ServerConfig::for_tests()` (feature `testing`), crate `jetty-e2e` | 15 | 17 |
| `crates/jetty-ui/src/command.rs`: `Command`, `CommandId`, `CommandSpec`, `WindowFacts`, `command_for_action` | 16 | 17, 18 |
| `Mirror` (`crate::mirror`), `PointerState`, `KeyMode`, `InputOwner`, `ClientApp::input_owner()`, `SettingsPort` | 17 | 18 |
| `ListState`, `PreviewState`, `RowMenu` under `crates/jetty-ui/src/overview/` | 18 | — |

## Decisions for the owner

Each plan lists the decisions it takes. These are the ones that change a rule or a tested behaviour. The plans take
the recommended choice; overrule one by editing the plan before it runs.

| # | Decision | Recommended | Plan | Issue |
|---|---|---|---|---|
| D1 | Keep `#[non_exhaustive]` on wire types? | Drop it from wire enums and view structs; amend standards §2 in the same commit | 13 | #198 |
| D2 | Add the `Clock` port the standards name? | No. Time is passed in as `now`; the server reads the clock once per loop iteration; amend §1.1 and §3 | 12, 15 | #249, #192 |
| D3 | "The UI never touches the filesystem" | Reword to "no file or process I/O on the UI thread; config and client state go through injected ports" | 12, 17 | #192, #214 |
| D4 | A bad config key | Lenient per-table load; every error reported; the server and tray tell the user | 05 | #204 |
| D5 | Server-opened dialogs | Ignore answers for 500 ms after opening and until held keys are released | 11 | #230 |
| D6 | The shells' environment | A removal list plus `TERM_PROGRAM`, in a new ADR | 07 | #238 |
| D7 | The reference engines in the gate | Move the rio-vt and alacritty adapters to a tool outside the workspace, run by hand | 02 | #242 |
| D8 | A font bundled for tests | Yes, one OFL monospace font, as an ADR-0024 entry | 10 | #223 |
| D9 | Output scrolled inside a region with a bottom margin | Keep the ruling; document the loss in the user docs | 06 | #252 |
| D10 | The history cap after a reflow | A reflow keeps its rows up to 4 times the cap; a bench in plan 19 can flip it | 19 | #251 |
| D11 | Tab ids on the wire | `SelectTab` and `MoveTab` carry `TabId` | 13 | #216 |
| D12 | A tray helper whose bus connection ended | Exit non-zero so the server restarts it | 09 | #233 |
| D13 | Finished plans | Delete after moving what live docs cite (git history keeps them) | 12 | #193 |

Each plan file opens with its own table of the decisions it takes, about ten rows each, with the cost of choosing
otherwise. Rows worth reading before the plan runs, beyond the table above:

- Plan 01: `multiple-versions = "deny"` with a skip list; the gate gains the script tests and a clippy run per app.
- Plan 04: the hook command gains an adapter id, and an installed global hook is asked about once to update it.
- Plan 05: a lock file beside `config.toml`; a failing key keeps the value in use on a reload.
- Plan 07: a synchronized update is held 2 s at most; the per-batch event bounds; `SpawnSpec::cwd` errors on a
  missing folder.
- Plan 08: which router panics kill one terminal and which end everything; a newer search supersedes an unanswered one.
- Plan 10: the cursor's contrast rule; a glyph may leave its cells by one cell at most (a new ADR refining ADR-0027).
- Plan 11: a dialog opener that finds a dialog open refuses; many tabs scroll or wrap to a third of the window.
- Plan 13: all 67 `#[non_exhaustive]` attributes go and a lint keeps wildcard arms out; `Input`, `SelectText` and
  `SelectTextAbs` are deleted; frame caps of 4, 16 and 64 MiB; an empty activation token is refused; #123 and #285 in.
- Plan 14: `jetty-config`'s I/O half depends on `jetty-platform`; the gate gains a Windows `cargo check` (the owner
  installs the target); `nix` stays; a settings lock that cannot be taken is reported and logged.
- Plan 15: ten test files move to scripted terminals and the rest keep real shells; `jetty-e2e` runs in the gate;
  an overflowed window is hidden at once.
- Plan 16: the ten rows where today's copies of a command disagree (the palette gains the commands that have no
  shortcut, Help drops rows that are not available, Promote Pane's target); two lines of the pinned menu snapshot
  change.
- Plan 17: the settings file's thread moves into `jetty-config`; messages before `WindowClosed` are always handled;
  a reconnect resets the needs-you count and ends every drag; the model mirror is `Mirror`, not `Session` (ADR-0006).
- Plan 18: one rule for the preview's source (#318); the Overview's search box gains paste and a byte cap; the row
  menu scrolls instead of opening a "Move to" submenu; "Search terminals", "Close Terminal"; #184 and #180 fixed.
- Plan 19: a preview keeps resizing the real terminal; a hidden view's renderer is retired; the adapter step's two
  time limits; the "worth fixing if" line of each verdict row; three landings, each with a release-gate run.

## Briefs for plans 13 to 19

Each brief was the starting point of its plan file. Where the two differ the plan file wins, and its decisions
table lists the departure.

### 13 Wire boundary

- **Goal.** One place decides how core types become wire types, every wire match is checked by the compiler, and
  every cap is enforced where the value is built and where it is decoded.
- **Issues.** #198, #199, #200, the jetty-protocol bullets of #203, the "Protocol clients" bullet of #196, the wire
  half of #216 (D11).
- **Shape.**
  - Drop `#[non_exhaustive]` from wire enums and view structs (D1); remove every wildcard arm it forced, including
    the defaults in `jetty-term/src/wire.rs` and the two validators in `jetty-protocol/src/caps.rs`.
  - Capped types (`WireName`, `WirePath`, a capped `Vec`) whose constructor cuts and whose `Deserialize` refuses;
    each shared cap defined once in `jetty-core` and aliased.
  - Every core/wire conversion in one `jetty-protocol` module, both directions, exhaustive.
  - Delete wire members with no production sender; `SelectTab` and `MoveTab` carry `TabId`; add a `Sync { id }`
    request the server echoes after its effects (plan 15 needs it for deterministic tests).
  - Smaller frame caps for the handshake and for client-to-server frames.
  - One client handshake function used by `jetty-ui` and `jetty-tray`.
  - Cut `messages.rs` and `caps.rs` as #203 describes; one exhaustive sample per enum for the round trip and the
    golden bytes.
- **Constraints.** One `PROTO_VERSION` bump for all of it; `SUPPORTED_PROTOS` stays one version; golden bytes move
  in the task that changes them. No behaviour change besides the removed members and the new caps.
- **Done when.** `git grep -n '_ =>' crates/jetty-protocol/src crates/jetty-term/src/wire.rs` shows no wildcard arm
  over a wire enum; a new `ClientMsg` variant without a router arm fails to compile (shown once in the plan's
  ledger); the gate is green with counts.

### 14 Platform seam

- **Goal.** OS code sits behind capabilities, shared file and launch code exists once, and the client and tray stop
  linking a PTY library.
- **Issues.** #239, #189, #225.
- **Shape.**
  - `jetty-platform` regrouped by capability (child watch, process facts, IPC endpoint, private files, desktop
    services), each a trait or a `cfg`-selected module; fd-level helpers no longer exported.
  - `dup_master_fd` behind a `pty` feature only `jetty-pty` enables; `nix` dropped or reduced to one use.
  - One `replace_file(path, bytes, options)` in `jetty-platform`, used by `jetty-persist`, `jetty-config`,
    `jetty-agents` and `jetty-tray`'s hints, with the options named at each call site (#189).
  - One `launch` module (target to argv, token environment, sibling-binary lookup with a `PATH` fallback) used by
    `apps/client` and `apps/tray`, with one round-trip test against the client's parser (#225).
  - The server's composition moves out of `apps/server/src/main.rs` into a function the drain bench shares, if
    plan 02 has not already done it.
- **Constraints.** No behaviour change except the guarantees #189 lists, each chosen per caller and written at the
  call site. `jetty-config` gains a dependency on `jetty-platform` only if the owner accepts it; otherwise the
  function takes the file mode as an argument and stays free of `cfg`.
- **Done when.** `cargo tree -p jetty-client-app -e normal | grep -c portable-pty` prints 0; one temp-file-and-rename
  implementation remains (`git grep -n 'fs::rename' crates` lists only it and the quarantine); the gate is green.

### 15 Server structure

- **Goal.** Router decisions are testable without a socket, a PTY or a wall clock, and `Router` is the model, the
  inbox and an effect executor.
- **Issues.** #249, #246.
- **Shape.**
  - Time first (D2): the router reads the clock once per loop iteration and passes `now` down; its intervals move
    into `ServerConfig`; tests stop copying private constants.
  - A scripted `TerminalSpawner` and in-memory `TerminalIo` (scripted bytes into a real `TermState`, recorded
    writes), with the owner type for the shared terminal state that #239 asks for.
  - The test harness: one set of helpers and timing values in `tests/common`; quiet-window waits replaced by the
    `Sync` barrier from plan 13; a `ServerConfig` constructor for tests; a small real-shell suite kept.
  - Then the cuts #246 names: `Connections` (one connection map, one `sync_visibility`, sends that report
    overflow), `Terminals`, `Placement` and the tab drop as state machines that take `now`.
  - `lib.rs` reduced to re-exports; reloadable settings listed once.
  - One headless end-to-end test crate that drives `jetty-ui`'s connection against the real server.
- **Constraints.** Each cut is its own task and leaves the integration suite green. No behaviour change. ADR-0011
  holds: threads and channels, the router never blocks.
- **Done when.** A unit test drives a `Router` through messages with a scripted terminal and a fake `now`; no test
  under `crates/jetty-server/tests` declares a copy of a router interval; #169's test waits on state, not on the
  next Overview; the gate is green three times in a row on a loaded machine (counts recorded).

### 16 UI commands

- **Goal.** One table of command specs is read by the menu bar, the context menus, the New button, the palette,
  shortcut dispatch and Help.
- **Issues.** #215, the menu-structure bullets of #218 (the `menus.rs` split, the three "menu keys" file names,
  disabled entries carrying made-up ids).
- **Shape.** A `command.rs` with `Command`, a spec per command (label, optional `Action`, placement,
  `available(&WindowFacts)`, `resolve(&WindowFacts) -> Option<Command>`), and one `WindowFacts` replacing
  `MenuContext` and `PaletteContext`. `Action → Option<Command>` becomes a total function. Help's rows come from
  the table, including the Overview's keys.
- **Constraints.** Labels, shortcuts and enabled rules stay as they are today, except where the copies disagree;
  each disagreement is listed in the plan with the choice taken. The pinned menu-letter snapshot stays.
- **Done when.** `git grep -n '"Split Right"' crates/jetty-ui/src` finds one production site; #130, #88 and #87 are
  fixed or shown to be fixed by the table; the gate is green.

### 17 UI app split

- **Goal.** `ClientApp`'s state lives in types with private fields and narrow methods; modes are one type; the
  app's I/O arrives through ports.
- **Issues.** #212, #213 (the restructuring), #214, the structural bullets of #219, #229 and #231.
- **Shape.**
  - Ports first (#214, D3): a settings port injected from `apps/client`; `Link` over any `Transport`; the
    `#[cfg(test)]` recorder removed; tests that feed `ServerMsg` values through `handle`.
  - `Mirror` (the model mirror and layout, `Default`, so a reset is one assignment), then `PointerState`, then a
    settings type that owns the file's values, the window's overrides and the pending writes.
  - `enum KeyMode` and one `input_owner()` feeding keys, pointer, the IME gate and one end-stale check (#213);
    `Key` paired with its `Text` before the mode chain (#220's wider fix).
  - `panes()` split into an input-and-layout half that needs no renderer and a paint half.
  - `conn.rs` cut as #229 and #140 describe; `lib.rs` exports only what `apps/client` and the bench use.
- **Constraints.** One group per task, each leaving the suite green. No behaviour change; every user-visible
  difference found on the way is a ruling in the ledger.
- **Done when.** `ClientApp` has no field written from more than one file; `reset` assigns whole types; the test
  harness runs the window's real frame order; the gate is green.

### 18 UI overview

- **Goal.** The Overview's list, preview and row menu are separate types, and its view returns its feedback
  instead of writing model fields.
- **Issues.** #217, the Overview-structure bullets of #218, #318 (paint and prepare choose the preview's source by
  one rule).
- **Shape.** `ListState`, `PreviewState`, `RowMenu` and a thin `OverviewState`; `list.rs` cut into row text,
  toolbar, rows and row menu; one `Vec` of `{ row, text, top }`; `route_update` moved to the app's session code;
  `WindowTarget` moved below both the model and the shell.
- **Constraints.** `overlay_tests.rs` is rewritten to drive behaviour, in the task that splits the type it pokes.
- **Done when.** No drawing code writes an `OverviewState` field; the module doc's "tested without a window" is
  true; the gate is green.

### 19 Perf

- **Goal.** Measure, then fix, the costs the review could only argue.
- **Issues.** #224, #251, the "for a performance plan" bullets of #203, #226, #228, #231, #240 and #250, and #310
  (idle power and frame time on the low-power and high-performance GPUs, to confirm the `low` default).
- **Shape.** A bench first for each item (`Grid::resize_cols` on a full history, row lookup inside one long line,
  `prepare` on a large grid and on a viewport-only change, style collection on a full history, a preview's
  per-push cost). Then one change per item, each accepted or rejected by `scripts/bench-ab.sh`.
- **Owner decisions inside it.** The history cap after a reflow (D10); whether a preview may resize the real
  terminal; shrinking or dropping renderers for hidden tabs.
- **Done when.** Each item has a recorded verdict (faster, no measurable change, rejected) with the noise-floor
  run beside it.

## Kickoff

Each plan runs in its own new session, with `superpowers:subagent-driven-development`, in the worktree its row
names. The session reads its plan file and this roadmap, keeps a ledger of rulings, and does not land.

## Issue index

| Issue | Plan | Issue | Plan | Issue | Plan | Issue | Plan |
|---|---|---|---|---|---|---|---|
| #189 | 14 | #205 | 04 | #221 | 11 | #237 | 07, 08 |
| #190 | 01 | #206 | 04 | #222 | 10 | #238 | 07 |
| #191 | 01 | #207 | 04 | #223 | 10 | #239 | 14 |
| #192 | 12 | #208 | 04 | #224 | 19 | #240 | 07 |
| #193 | 12 | #209 | 04 | #225 | 14 | #241 | 02 |
| #194 | 01 | #210 | 05 | #226 | 10 | #242 | 02 |
| #195 | 12 | #211 | 04, 05 | #227 | 07 | #243 | 02 |
| #196 | 01, 03, 12, 13 | #212 | 17 | #228 | 06 | #244 | 02 |
| #197 | 03 | #213 | 11, 17 | #229 | 11, 17 | #245 | 02 |
| #198 | 13 | #214 | 17 | #230 | 11 | #246 | 15 |
| #199 | 13 | #215 | 16 | #231 | 11, 17 | #247 | 08 |
| #200 | 13 | #216 | 11, 13 | #232 | 09 | #248 | 06, 08 |
| #201 | 03 | #217 | 18 | #233 | 09 | #249 | 15 |
| #202 | 03 | #218 | 11, 16, 18 | #234 | 09 | #250 | 08 |
| #203 | 03, 13 | #219 | 11, 17 | #235 | 09 | #251 | 19 |
| #204 | 05 | #220 | 11 | #236 | 09 | #252 | 06 |

Issues that joined plans 13 to 19 after the review:

| Issue | Plan | Issue | Plan | Issue | Plan | Issue | Plan |
|---|---|---|---|---|---|---|---|
| #87 | 16 | #131 | 19 | #184 | 18 | #306 | 14, 15 |
| #88 | 16 | #140 | 17 | #186 | 14 | #318 | 18 |
| #122 | 18 | #158 | 17 | #187 | 15, 17 | #341 | 15 |
| #123 | 13 | #161 | 18 | #269 | 15 | #348 | 17 |
| #125 | 13 | #168 | 16 | #282 | 19 | #349 | 14 |
| #126 | 14 | #175 | 16 | #285 | 13 | | |
| #130 | 16 | #180 | 18 | #292 | 19 | | |
| | | | | #295 | 14 | | |
