# V1 Git Context and Workspaces Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every terminal knows its git context (repo resolved through git's common dir, worktree, branch). Tabs show a branch label and a per-repo tint. Workspaces become free-form: create, rename, switch, and move tabs and terminals between them. Two settings shape them: auto workspace per repo (new terminals go to their repo's workspace; a `cd` into another repo offers a move in a toast) and window mode (one workspace per window, or a switcher dropdown left of the tabs). A third setting picks whether new terminals open as tabs or windows.

**Architecture:**
- `jetty-core` gains pure context types (`RepoId`, `GitContext`, `TerminalContext`), message-shaped ports (`ContextProvider`, `ContextService`, `ContextSink`, `ContextSpawner`), and workspace operations in a new child module `lifecycle/workspaces.rs`.
- A new adapter crate `jetty-context` (standards §1.2 names it) holds `GitProvider` and the **context host**: one thread, `jetty-context`, that resolves folders, coalesces refreshes and polls watched files. The router talks to it only through `ContextService` (non-blocking sends) and gets answers as `RouterMsg::Context`. Nothing runs on a PTY reader thread or the render loop.
- The router keeps folder tracking as it is (OSC 7 through `Model::set_cwd`, `/proc` through `observe_cwds`) and asks for a lookup whenever a terminal's folder changes, and a refresh at each prompt.
- The client keeps the settings and tells the server what it needs with `ClientMsg::SetPrefs` (ADR-0016 precedent: the client owns live-reloaded settings). Context reaches clients per terminal in `WorkspaceView.terminals`, so the Overview plan (#16) can sub-group by worktree.

**Tech Stack:** Rust 1.100 (edition 2024); the `git` program at run time (2.56.1 on the owner's machine), no new crate dependency. Existing workspace crates: crossbeam-channel 0.5, egui/eframe 0.38, postcard 1, serde 1 (protocol and config only), tempfile 3 (dev). `jetty-platform::PidFd` for the child-process timeout.

**Spec:** `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` §5.1 (context, workspace), §5.2 (tab tint and branch from the focused terminal), §7.1 (branch label, tint, switcher, new-terminal target, menus), §7.6 (Overview sub-groups by worktree; consumed later), §7.7 (all of it), §7.9 (window mode, auto workspace per repo, new-terminal target). Issues: #14 (this plan), the three settings from #48. Binding: `docs/engineering/standards.md`, ADR-0001, ADR-0004 (message-shaped ports), ADR-0006 (vocabulary), ADR-0011 (threads), ADR-0012 (wire evolution), ADR-0014 (`AttachTo` reuse), ADR-0016 (client-resolved settings).

## Owner decisions — approved

The owner approved this plan's decisions on 2026-12-07. Treat each "decision to confirm with the owner" below as **decided to the recommendation**; pre-flight still verifies the facts each one rests on, and a fact that turns out false reopens that decision (stop and ask).

Decided: D1–D7 as recommended, with two additions:
- **D1, with emphasis.** Use the installed `git`: it respects the user's git config, and the same approach carries to Windows and macOS later. A broken or slow `git` must never affect a terminal. The defensive wrapper in Global Constraints ("Defensive git wrapper") is binding, and each of its rules has a test in Task 3. Only `git rev-parse` is ever run (the reftable branch fallback uses `rev-parse --abbrev-ref`, not `symbolic-ref`). Most refreshes read `HEAD` directly and spawn nothing.
- **No F-key defaults** (owner: Midnight Commander and htop use them). This plan binds no new default shortcuts at all: `new_workspace` and `rename_workspace` ship unbound.

Also on 2026-12-07: features first. Performance is a later focused wave, so this plan's only gate is `scripts/check.sh`. Menus are arranged by noun (Terminal, Tab, Workspace, Window, View, Help), with chord letters derived by the polish plan.

## Decisions to confirm with the owner (recommendation first; the plan is written to the recommendation)

- **D1. How git is read.** *Recommended:* run `git` once per lookup for discovery, read `HEAD` directly for the branch. One call, `git -C <cwd> rev-parse --path-format=absolute --git-dir --git-common-dir --is-bare-repository --is-inside-work-tree --show-toplevel`, finds the git dir, the common dir (one per repo, shared by all worktrees), and the worktree root. The branch comes from reading `<git-dir>/HEAD` (`ref: refs/heads/X`, or a hex object id when detached). When `HEAD` holds reftable's placeholder `ref: refs/heads/.invalid`, the branch comes from `git rev-parse --abbrev-ref HEAD` instead (`HEAD` in its output means detached; then `git rev-parse --short=7 HEAD`). Discovery is cached per folder, and the cache entry is checked by reading `HEAD`, so a prompt in a known repo costs one small file read and no process.
  - Evidence (checked while writing this plan): git 2.56.1. 50 runs of the rev-parse call took 47 ms in all (about 0.94 ms each; this repo's worktree, warm cache, load average 1.1). In a bare repo and inside `.git`, rev-parse prints the first four lines and then exits 128 at `--show-toplevel` ("must be run in a work tree"), so one call covers every case. A `git init --ref-format=reftable` repo has `HEAD` = `ref: refs/heads/.invalid`. There, `git rev-parse --abbrev-ref HEAD` printed `topic` on a branch and `HEAD` when detached, and exited 128 on an unborn branch (checked 2026-12-07). This worktree's `.git` file points at `…/jetty/.git/worktrees/<name>`, whose `commondir` file says `../..`.
  - Why: git itself handles worktrees, submodules, bare repos, `safe.directory` (it refuses a repo owned by another user, so we show no context), ceilings, and reftable. Git's plans make reftable the default for new repos in a future major release (from memory of git's BreakingChanges document; NOT CHECKED against its current text). That would break any branch reading that only parses `HEAD`. No dependency is added, so `cargo deny` is unaffected.
  - Costs: needs `git` on the server's `PATH` (without it: no context, logged once). About 1 ms of the context thread per folder change. A child process per lookup means a timeout (2 s, then kill) and a scrubbed environment (no inherited `GIT_*`).
  - Alternatives: (a) read `.git` files only: no process, microseconds, about 150 lines. It must re-implement discovery (`.git` files, `commondir`, bare detection, ceilings, `safe.directory`), and it cannot read a branch from a reftable repo. Wrong if git ever stops shipping the reftable placeholder. (b) `gix`: correct and in-process, but a large dependency tree (crate count NOT MEASURED; the lockfile has 515 packages today and `gix` is not among them), and its reftable support is NOT CHECKED. (c) `git2`: links C libgit2 (vendored build or system library) and has no reftable support. Rejected.
- **D2. Where context runs.** *Recommended:* one `jetty-context` thread in the new `jetty-context` crate. The router sends `locate`/`refresh`/`forget` over an unbounded channel and never waits. A provider panic is caught on that thread (the terminal gets no context). With 30 terminals, a server start or a restore costs about 30 discoveries, roughly 30–60 ms of that thread, deduplicated by folder; the router does nothing extra but send. *Alternative:* resolve on the router thread with a time budget: no thread, but each `cd` would hold every client's commands for about 1 ms (much longer on a slow or hung filesystem). That goes against standards §1.4 ("context … runs off the hot path … reaches the server event loop as messages").
- **D3. When context refreshes.** *Recommended:* (1) when a terminal's folder changes (OSC 7 or the `/proc` observation the router already makes every 500 ms for attached clients), (2) at each prompt (`CommandEvent::Prompt`), coalesced to at most one resolve per terminal per second (a request inside the second runs at its end), and (3) a poll every 2 s of the mtimes of each distinct watched file (`<git-dir>/HEAD`, plus `<common-dir>/reftable/tables.list` when it exists). The poll catches a `git switch` run in another terminal or an editor. Its idle cost is a handful of `stat` calls every 2 s, and only while some terminal is in a repo. *Alternative:* inotify watches through `notify` (already a dependency, 8.2.2): instant, no polling, but each git dir is watched as a directory (git replaces `HEAD` by rename), every `index.lock` churn wakes the thread and must be filtered, and there are watch limits. Wrong if a two-second lag after an external branch switch annoys.
- **D4. How tint colours are chosen.** *Recommended:* the client hashes the repo id (the common dir path) with FNV-1a 32 into 12 slots of the colour scheme's ANSI palette: indices 1–6 and 9–14 (red, green, yellow, blue, magenta, cyan, normal and bright). The tint is the same in every window and across restarts, and it follows the colour scheme. It is drawn as a 3 px stripe on the tab's left edge plus the tab fill blended 12% toward it. Cost: two repos share a colour with probability 1/12. *Alternative:* the server assigns the lowest free slot per live repo: no collision up to 12 repos, but colours change after a restart. A per-repo colour setting can come later (issue).
- **D5. Choosing a workspace that another window shows (switcher mode).** *Recommended:* swap. This window shows the chosen workspace, and the other window shows the workspace this one was showing. Nothing is created or closed. *Alternatives:* close the other window (its workspace moved away); or refuse with a notice. Wrong if users find their other window changing under them more confusing than losing it.
- **D6. Where a moved or newly placed terminal goes when its destination workspace is not in this window.**

  | Destination | Window mode `window` | Window mode `switcher` |
  |---|---|---|
  | shown in this window | stays here | stays here |
  | shown in another window | goes there; this window shows the notice "Moved to *name*, open in another window." | same |
  | detached or new | the server sends `OpenWindow` (a window opens for it) | auto placement and "Move to *repo* workspace": this window switches to it. A move picked from a menu leaves it detached in the switcher list |

  *Alternative:* never follow: a detached destination always stays detached, with a notice. Cheaper (no `OpenWindow` or switch path), but in window mode a workspace is reachable only through a window, so the moved tab would vanish from view.
- **D7. Auto placement waits for the repo.** *Recommended:* with auto workspace per repo on, a new tab whose folder's repo is not already known is created only when the lookup answers, or after `PLACEMENT_WAIT` = 250 ms (then in the current workspace). The tab appears a few milliseconds later than today and never jumps. When the folder comes from a terminal whose context is known (New Tab in the focused pane's folder, the common case), placement is immediate. *Alternative:* create the tab at once in the current workspace and move it when its context arrives. Simpler, but the tab flickers in one workspace and then moves.

Smaller calls this plan makes itself (each is cheap to change):
- Defaults: `window_mode = "window"` (today's behaviour), `auto_per_repo = false`, `new_terminal = "tab"`. The three settings live in the file only. No menu toggles (spec §7.9: no settings screen in v1).
- Auto placement applies to new tabs (`Launch` with `NewTab`) and reopened sessions. It never applies to splits or the scratch terminal. A new window always gets a new workspace. If its first terminal's first context is a repo that has no workspace yet, the window's workspace *adopts* it: it is renamed after the repo (unless the user renamed it) and marked as that repo's.
- A repo workspace is named after the repo (`jetty`); if another workspace has that name, `jetty-2`, `-3`, … A renamed workspace keeps its name. An emptied repo workspace is retired like any other and recreated when needed.
- The repo name is the common dir's parent folder name when the common dir is called `.git`, otherwise the common dir's name without a `.git` suffix (`proj.git` → `proj`, a submodule's `.git/modules/sub` → `sub`).
- No offer for the scratch terminal (it belongs to the window). A workspace's only tab (or a lone terminal in it) cannot be moved out; the client says so, as it does for Move Tab to New Window.
- Toast: 8 s, overlaid at the bottom right (it never reflows the panes, unlike the notice line, #42). A newer offer replaces an older one. Copy: "This terminal is now in *repo*" with the button "Move to *repo* workspace". The server sends offers only to a client whose prefs have auto workspace per repo on.
- Branch label: the branch name cut to 24 characters (`…`); a detached `HEAD` shows `@` plus 7 hex digits; unknown shows nothing. The tab title order (`view::tab_title`) does not change.
- `new_terminal = "window"`: New Tab (its shortcut, the "+" button, File > New Tab) and every New Tab with Profile open a new window running that profile in the focused terminal's folder. Splits, New Window and reopen are unchanged.

## Files by task

| Task | Creates | Modifies (⚠ = overlap with a parallel plan) |
|---|---|---|
| 0 | none | this plan (Rulings ledger, only for a mismatch) |
| 1 | `crates/jetty-core/src/context.rs` | `crates/jetty-core/src/{model.rs ⚠, lifecycle.rs ⚠, ports.rs ⚠, lib.rs ⚠}` |
| 2 | `crates/jetty-core/src/lifecycle/workspaces.rs` | `crates/jetty-core/src/{model.rs ⚠, lifecycle.rs ⚠, lifecycle/windows.rs (test helper moved), lib.rs ⚠}` |
| 3 | `crates/jetty-context/{Cargo.toml, src/lib.rs, src/git.rs, tests/git.rs, tests/fake_git.rs}` | root `Cargo.toml` (`[workspace.dependencies] jetty-context`), `Cargo.lock`, `crates/jetty-platform/src/{proc.rs, lib.rs}` (`lower_thread_priority`) |
| 4 | `crates/jetty-context/src/host.rs` | `crates/jetty-context/src/lib.rs` |
| 5 | none | `crates/jetty-config/src/{settings.rs ⚠, lib.rs}` |
| 6 | none | `crates/jetty-protocol/src/{messages.rs ⚠, caps.rs ⚠, lib.rs ⚠}`, `crates/jetty-protocol/tests/{golden.rs ⚠, external_construction.rs}` |
| 7 | `crates/jetty-server/src/router/context.rs`, `crates/jetty-server/tests/context.rs`, `crates/jetty-server/tests/common/context.rs` | `crates/jetty-server/{src/lib.rs ⚠, src/router.rs ⚠, src/router/commands.rs ⚠, src/router/launch.rs ⚠, src/view.rs ⚠, tests/common/mod.rs ⚠}`, `apps/server/{Cargo.toml, src/main.rs ⚠}`, `tools/jetty-drainbench/src/main.rs` ⚠ |
| 8 | `crates/jetty-server/src/router/workspaces.rs`, `crates/jetty-server/tests/workspaces.rs` | `crates/jetty-server/src/{router.rs ⚠, router/commands.rs ⚠, client.rs ⚠, session.rs ⚠}` |
| 9 | `crates/jetty-server/tests/auto_workspace.rs` | `crates/jetty-server/src/{router.rs ⚠, router/context.rs, router/workspaces.rs, router/launch.rs ⚠, router/windows.rs}` |
| 10 | `crates/jetty-ui/src/context.rs` | `crates/jetty-ui/src/{lib.rs, tabs.rs ⚠, app.rs ⚠, app/session.rs ⚠, app/view.rs ⚠}` |
| 11 | `crates/jetty-ui/src/workspaces.rs`, `crates/jetty-ui/src/app/workspaces.rs` | `crates/jetty-ui/src/{lib.rs, menus.rs ⚠, tabs.rs ⚠, palette.rs ⚠, app.rs ⚠, app/session.rs ⚠, app/view.rs ⚠, app/commands.rs ⚠ (one delegating arm)}`, `crates/jetty-config/src/keys.rs` ⚠, `apps/client/src/main.rs` ⚠ (registers `WorkspaceSource`) |
| 12 | `crates/jetty-ui/src/toast.rs` | `crates/jetty-ui/src/{lib.rs, app.rs ⚠, app/session.rs ⚠, app/workspaces.rs}` |
| 13 | none | `apps/client/src/main.rs` ⚠, `crates/jetty-ui/src/{app.rs ⚠, app/windows.rs, app/workspaces.rs, app/commands.rs ⚠ (one arm)}` |
| 14 | `docs/adr/NNNN-git-context-and-workspaces.md`, `docs/user/workspaces.md` | this plan (Results, Rulings ledger) |

## Global Constraints

- **Standards in full** (`docs/engineering/standards.md`): `jetty-core` stays pure (no I/O, threads, OS, GUI, serde; `Arc` and plain traits are fine). `thiserror` in libraries, `anyhow` only in `apps/*`, `tools/*` and tests. No `unwrap`/`expect` outside tests except documented invariants. Rustdoc on every public item, a module doc on `jetty-context/src/lib.rs` saying what it must not depend on (no GUI, no protocol). `#![forbid(unsafe_code)]`. `#[non_exhaustive]` on new public protocol and config types. `scripts/check.sh` before every commit. Conventional Commits scoped by crate. Stage by path.
- **Vocabulary (ADR-0006):** window, workspace, tab, terminal, session, context. UI copy: "Workspace" (menu), "New Workspace", "Rename Workspace…", "Switch to Workspace", "Move Tab to Workspace", "Move Pane to Workspace", "Move to *repo* workspace". Code names follow (`WorkspaceSummary`, `GitContext`, `RepoId`).
- **The UI never touches git or the filesystem** (standards §1.1). It reads context only from `WorkspaceView.terminals`.
- **Hot paths (standards §1.4):** nothing in this plan runs on a PTY reader thread. The router does no I/O for context: it sends to the context host and handles `RouterMsg::Context`. The UI computes tab decorations when a workspace view or the colour scheme arrives, never per frame (issue #38 is about the existing per-frame allocation; do not add to it).
- **Context ports are message-shaped (ADR-0004):** owned data in, owned data out, no borrowed callbacks. `ContextProvider::resolve` may block on I/O but is called only on the context host's thread and must return within its own timeout (`GIT_TIMEOUT` = 2 s).
- **Defensive git wrapper (binding, owner D1; tests in Task 3).** A broken or slow `git` must never affect a terminal:
  - **Only `git rev-parse`.** Every invocation is `git --no-pager -c core.fsmonitor=false -c color.ui=false -C <cwd> rev-parse …`. No other subcommand is ever run: nothing that runs hooks or fsmonitor, takes locks, reads the index, or touches the network.
  - **No interaction, no pager, stable output.** stdin is `/dev/null`; stderr is discarded; stdout is read up to `MAX_GIT_OUTPUT` (64 KiB, the rest ignored). The environment is the server's minus every `GIT_*` variable, plus `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`, `GIT_PAGER=cat` and `LC_ALL=C`. Paths come with `--path-format=absolute`. `HOME` and `XDG_CONFIG_HOME` are kept, so the user's git config applies.
  - **Lower priority.** The context host thread sets its own nice value to `CONTEXT_NICE` = 10 when it starts (`jetty_platform::lower_thread_priority`). On Linux the nice value is per thread and a child inherits its forking thread's, so `git` runs at nice 10 too.
  - **Hard timeout.** After `GIT_TIMEOUT` (2 s) the child gets `SIGKILL` and is reaped (`wait`). No zombie, no thread left waiting.
  - **Bounded concurrency.** At most one `git` child at a time (`MAX_GIT_CHILDREN` = 1): the single host thread runs providers one after another, with no pool.
  - **Back-off.** A failure (timeout, death by signal, an exit code other than 0 or 128, or output that doesn't parse) suspends spawning for its key: the folder's last known common dir, else the folder. The suspension is `BACKOFF_START` (5 s), doubling per consecutive failure up to `BACKOFF_MAX` (300 s); a success resets it. While suspended, a cached discovery is still used; with none, there is no context. "Not a repository" (exit 128 with fewer than four lines) is an answer, not a failure.
  - **`git` missing.** A spawn error `NotFound` or `PermissionDenied` turns spawning off for `GIT_RECHECK` (60 s) and logs once per server life at `info`. Meanwhile there is no context and no user notice.
  - **Most refreshes spawn nothing.** A folder already discovered costs one read of `<git-dir>/HEAD`. Only a new folder, a stale cache entry, or a reftable repo's branch spawns `git`.
- **Constants (exact):** `GIT_TIMEOUT` 2 s; `MAX_GIT_OUTPUT` 64 KiB; `CONTEXT_NICE` 10; `MAX_GIT_CHILDREN` 1; `BACKOFF_START` 5 s, `BACKOFF_MAX` 300 s; `GIT_RECHECK` 60 s; `MAX_HEAD_BYTES` 4096; discovery cache 256 entries (cleared when full); `HostConfig::default()` = `{ watch_poll: 2 s, refresh_min: 1 s }`; `PLACEMENT_WAIT` 250 ms; `TOAST_TIME` 8 s; `MAX_BRANCH_LABEL` 24 chars; tint stripe 3 px, fill blend 0.12; `TINT_SLOTS = [1, 2, 3, 4, 5, 6, 9, 10, 11, 12, 13, 14]`.
- **Settings (exact TOML):** top level `new_terminal = "tab" | "window"` (default `"tab"`); `[workspaces]` with `window_mode = "window" | "switcher"` (default `"window"`) and `auto_per_repo = true | false` (default `false`). Unknown values and keys are errors, like every other setting.
- **Wire evolution (ADR-0012):** every wire change in this plan lands in Task 6 under **one** `PROTO_VERSION` bump: main's value + 1 at landing (main is 5 at fccc12f, so 6 if this plan lands first; the agent plan also bumps). Append only. Variant numbers below are expected for main at fccc12f: `ClientMsg` ends at `Launch` = 29, so `SetPrefs` 30, `SwitchWorkspace` 31, `RenameWorkspace` 32, `MoveTabToWorkspace` 33, `MoveTerminalToWorkspace` 34; `ServerMsg` ends at `TabDropOffered` = 10, so `Workspaces` 11, `RepoOffer` 12. Re-derive them at landing by counting each enum from 0, and update the golden bytes and the last-variant pins in `golden.rs`.
- **`ADR numbers`** are taken at landing (next free in `docs/adr/`; 0017 at fccc12f).
- **Verification is `scripts/check.sh` only** (owner decision 2026-12-07: features first, performance is a later focused wave). This plan runs no benchmark, drainbench, windowed gate, latency probe or owner performance session. The standing design rules still bind (context lookups off the router thread, nothing blocks a PTY read loop or the render loop, no per-frame allocation on hot paths). Costs this plan would otherwise have measured become draft issues for the performance wave (Task 14).
- **Menus:** the menu bar is arranged by noun (decided 2026-12-07): Terminal, Tab, Workspace, Window, View, Help. This plan's Workspace menu is that menu. Add items only through `menus.rs`'s existing structure (`item`, `menu_button`). The polish plan derives keyboard menu letters from labels automatically; invent no mnemonic scheme. If the polish plan has landed, give explicit letters only where the automatic choice is poor (Task 11).
- **`crates/jetty-ui/src/app/commands.rs` (1102 lines, #50):** new UI behaviour goes in new modules (`app/workspaces.rs`, `workspaces.rs`, `toast.rs`). `commands.rs` gets at most one delegating match arm per task. If #50 has split the file, put the arm wherever `Command` is now dispatched.
- **Parallel execution.** This plan may run alongside the agent subsystem plan (`2026-12-06-v1-agent-subsystem.md`, wave 3, being refreshed on `plan/v1-agents-refresh`), the performance plan (`2026-12-06-v1-performance.md`, paused after its current task; its Task 7 terminal-op move is not in flight), the Overview plan (#16, being written) and the polish plan. Never base work on their unlanded branches. **Whichever lands second rebases onto `main`, re-reads every file both changed, rebuilds and re-runs `scripts/check.sh` (name the counts).** Keep hunks separable:
  - **Router (`router.rs`, `router/commands.rs`)**, shared with the agent plan (`RouterMsg::Agent`, `router/agents.rs`, status in `term_events`) and with whatever the paused performance plan landed before pausing (pre-flight checks; e.g. its Task 6 `persist.rs`). New behaviour goes in new modules (`router/context.rs`, `router/workspaces.rs`). `router.rs` and `commands.rs` get one-line calls, one new `RouterMsg` variant, new `Router` fields, and new `ClientMsg` arms. Do not touch `terminal_command` or `guarded`, so the later performance wave can move terminal commands without conflicts.
  - **`on_command_event` (`router/launch.rs:148`)**: the agent plan hooks its status engine there; this plan adds one line (`self.context.refresh(t)` on `Prompt`). Keep it a separate statement.
  - **`TerminalView` and `WorkspaceView.terminals`**: the agent plan defines `TerminalView { id, status, status_msg, agent }` and `WorkspaceView.terminals: Vec<TerminalView>`. This plan needs the same list with `context`. The plan that lands first creates the struct and the field. The second appends only its own fields to `TerminalView` (here: `context: Option<ContextView>`) and fills them in the same `workspace_view` loop. There is one `TerminalView`, never two.
  - **`tab_bar` (`tabs.rs:48`)**: the agent plan reads `TabView.status` inside the bar. This plan adds two parameters (`decos`, `workspaces`). Merge both.
  - **`client.rs` `Latest`/`LatestSlot`** (`client.rs:161-176`): this plan adds one slot (`workspaces`) and one method (`Outbox::workspaces`), nothing else.
  - **`ServerConfig`** (`lib.rs:43`): this plan appends `context`. The agent plan appends `agents` and `hook_socket`. Construction sites: `apps/server/src/main.rs`, `crates/jetty-server/tests/common/mod.rs:84`, `tools/jetty-drainbench/src/main.rs:276`.
  - **`jetty-core` `model.rs`/`lifecycle.rs`**: the agent plan adds `TerminalInfo.agent: Option<AgentInfo>` (today `Option<String>`) and `SessionRecord.agent`. This plan adds `TerminalInfo.context` and `Workspace.{repo, renamed}`. Append fields; keep literals with `..` where possible.
  - **`settings.rs`, `keys.rs`, `menus.rs`, `app.rs`, `app/view.rs`, `app/session.rs`**: the agent plan adds `[activity_panel]`, actions, a View menu item, the panel and the consent dialog. The polish plan adds menu chords. Append; do not reorder.
  - **Overview plan (#16)**: it consumes `TerminalView.context` (sub-group by `worktree`) and `ServerMsg::Workspaces`. If it lands first and already defines a workspace list message, extend that message instead of adding `Workspaces`, and record a ruling.

## Pre-flight (Task 0, no commit; verify before acting)

A false claim is a ruling for the ledger. One that reopens an owner decision: stop and ask.
- [x] `git log main --oneline -30`. Note what landed from the performance, agent, Overview and polish plans, and #50.
- [x] Re-verify the symbols this plan cites, at the lines given (fccc12f): `Model::set_cwd` (`lifecycle.rs:477`, returns `()`), `Model::observe_cwd` (`:485`, returns `bool`), `create_workspace` (`:108`), `retire_if_empty` (`:136`), `free_workspace_name` (`:178`), `new_tab_with` (`:210`), `reopen_closed` (`:442`), `detach_window`, `windows.rs` `move_tab_to_new_workspace` (`:11`), `move_tab_to_workspace` (`:36`), `attach_window_to` (`:72`), `attach_window_to_new` (`:84`), `take_tab` (`:97`). `TerminalInfo` (`model.rs:39`), `Workspace` (`model.rs:86`). Router: `RouterMsg` (`router.rs:43`), `Client` (`:71`), `handle` (`:236`), `attach` (`:251`), `detach` (`:296`), `apply` (`:358`), `spawn` (`:410`), `refresh` (`:484`), `known_cwd` (`:598`), `observe_cwds` (`:609`), `term_events`'s `TermEvent::Cwd` arm (`commands.rs:255`), `Router::launch` (`launch.rs:50`), `on_command_event` (`launch.rs:148`), `next_wake` (`router/windows.rs:104`), `workspace_view` (`view.rs:11`).
- [x] **Performance plan** (paused; re-verify only what it landed before pausing): `Router::new`'s signature, `persist.rs` if present, `TestServer::start_with_config` and the `ServerConfig` literal in `tests/common/mod.rs`.
- [x] **Agent plan** (re-verify if landed): `TerminalView`, `WorkspaceView.terminals`, `TabView.status`, `RouterMsg::Agent`, `TerminalInfo.agent`'s type, the `tab_bar` signature, `ServerConfig.agents`, its `PROTO_VERSION`, its `ClientMsg`/`ServerMsg` last variants, its ADR number, and whether `jetty-core/Cargo.toml` gained features.
- [x] **#50 and the polish plan:** where `Command` is dispatched (`app/commands.rs:315` `run` at fccc12f), where `Dialog` lives (`app.rs:193`), how `PaletteContext` is built (`commands.rs:582`), and whether menu items gained letter overrides.
- [x] `PROTO_VERSION` on main (`crates/jetty-protocol/src/lib.rs:37`; 5 at fccc12f) and the last variant of each message enum.
- [x] Tools: `git --version` (≥ 2.45 for `--ref-format=reftable` in Task 3's test; 2.56.1 when written); that `git -C <bare repo> rev-parse … --show-toplevel` still prints four lines before exiting 128 (D1 relies on it; Task 3 pins it); and that `rev-parse --abbrev-ref HEAD` answers a branch name in a reftable repo.
- [x] `rustix::process::setpriority_process` exists with the workspace's rustix features (`process` is on; rustix 1.1.6 has it at `src/process/priority.rs:130`).
- [x] `jetty_platform::PidFd::{open, wait_exit, send_signal}` and `Signal::Kill` (`crates/jetty-platform/src/proc.rs:48-115`).
- [x] `wc -l crates/jetty-core/src/lifecycle.rs crates/jetty-server/src/router.rs crates/jetty-ui/src/app.rs crates/jetty-ui/src/app/commands.rs crates/jetty-protocol/src/messages.rs`: new code goes into the new modules named below, not into these files.

## Review Focus

1. **Odd repositories:** a linked worktree (all worktrees one repo, one tint), a submodule (its own repo, named after the submodule), a bare repo or the inside of `.git` (repo, no worktree), a detached `HEAD`, an unborn branch (a fresh `git init` shows its branch name), a reftable repo, a folder that is not a repo, a deleted folder. Expected: correct or empty context, never a crash or a hang. → Task 3 tests `worktrees_share_one_repo`, `submodule_is_its_own_repo`, `bare_repo_has_no_worktree`, `detached_head_shows_short_id`, `unborn_branch_is_named`, `reftable_branch_is_read`, `not_a_repo_is_none`, `missing_folder_is_none`.
2. **`git` misbehaves:** missing from `PATH`, hangs, crashes, or prints garbage. Expected: no context for that lookup, no stuck thread, no zombie, no repeated spawning, no other terminal delayed past the timeout. → Task 3 tests `missing_git_gives_no_context_and_is_rechecked_later`, `hung_git_is_killed_and_reaped`, `crashing_git_gives_no_context_and_backs_off`, `garbage_output_gives_no_context_and_backs_off`; Task 4 tests `a_panicking_provider_does_not_kill_the_host`, `resolves_never_overlap`.
3. **A `cd` storm or a prompt flood** (a script that `cd`s in a loop, Enter held down in a non-repo folder, 30 terminals restoring in one folder). Expected: bounded lookups, router unaffected. → Task 4 tests `same_folder_burst_resolves_once`, `refreshes_are_coalesced_to_one_per_interval`.
4. **Workspace moves racing window lifetimes:** a move or switch naming a workspace that just closed, a tab of another window, the only tab, a swap with a window that disconnects, a placement whose window closed before the lookup answered. Expected: refused or placed sensibly, never a panic, never a lost tab. → Task 2 tests `move_only_tab_is_refused`, `switch_to_unknown_or_current_is_refused`; Task 8 tests `move_tab_of_another_window_is_ignored`, `switch_to_a_workspace_that_closed_is_ignored`; Task 9 test `placement_after_the_window_left_still_creates_the_tab`.
5. **The toast nags or misleads:** a branch switch, a move between worktrees of one repo, leaving a repo, or the scratch terminal must not offer; an offer must not repeat until the repo changes again, and must not appear when the setting is off. → Task 1 tests `branch_change_is_a_change_without_offer`, `worktree_change_in_same_repo_never_offers`, `leaving_a_repo_does_not_offer`, `scratch_terminals_never_get_offers`; Task 9 tests `cd_into_another_repo_sends_one_offer`, `auto_off_never_places_or_offers`; Task 12 test `offer_ignored_when_auto_is_off`.

---

### Task 1: Core context types, ports, and per-terminal context

**Files:**
- Create: `crates/jetty-core/src/context.rs`
- Modify: `crates/jetty-core/src/model.rs` (`TerminalInfo.context`), `crates/jetty-core/src/lifecycle.rs` (`spawn_info` fills `context: None`; `set_cwd` returns `bool`; `set_context`), `crates/jetty-core/src/ports.rs` (four traits), `crates/jetty-core/src/lib.rs` (module and re-exports). Callers of `set_cwd` need no change: the new `bool` may be ignored (`must_use_candidate` is allowed workspace-wide)

**Interfaces:**
- Produces in `jetty_core::context` (re-exported from `jetty_core`), all `Clone, Debug, PartialEq, Eq`:
  - `pub struct RepoId(String)` (`Hash, Ord`): `RepoId::new(common_dir: String) -> Self`, `as_str(&self) -> &str`. Doc: the repo's common git directory, absolute, so every worktree of a repo has the same id.
  - `pub enum Branch { Named(String), Detached(String), Unknown }` (`Default` = `Unknown`; `Detached` holds an abbreviated object id).
  - `pub struct GitContext { pub repo: RepoId, pub repo_name: String, pub worktree: Option<String>, pub branch: Branch }` (`worktree` is the worktree root; `None` for a bare repo or inside the git dir).
  - `#[non_exhaustive] pub enum ContextFact { Git(GitContext) }`.
  - `pub struct TerminalContext { pub git: Option<GitContext> }` (`Default`), with `TerminalContext::from_facts(facts: Vec<ContextFact>) -> Self` (last fact of each kind wins).
  - `pub enum ContextKey { Terminal(TerminalId), Probe(u64) }` (`Copy, Hash`).
  - `pub struct ContextChange { pub first: bool, pub repo_changed: bool, pub offer: Option<GitContext> }`.
- Produces in `jetty_core::ports`, each with its contract in rustdoc (standards §1.3):
  ```rust
  pub trait ContextProvider: Send {
      /// Stable id ("git").
      fn id(&self) -> &'static str;
      /// The context of absolute folder `cwd`, or None. Called only on the context host's
      /// thread; may block on I/O but returns within its own timeout; never panics on any input.
      fn resolve(&mut self, cwd: &str) -> Option<ContextFact>;
      /// Absolute files whose mtime change means `fact` may be stale.
      fn watch(&self, fact: &ContextFact) -> Vec<String>;
  }
  /// Receives answers; called on the host's thread; must not block.
  pub trait ContextSink: Send + Sync { fn context(&self, key: ContextKey, ctx: TerminalContext); }
  /// Resolves contexts off the caller's thread. Every method returns at once.
  pub trait ContextService: Send {
      fn locate(&self, key: ContextKey, cwd: String);
      fn refresh(&self, terminal: TerminalId);
      fn forget(&self, terminal: TerminalId);
  }
  /// Starts a ContextService that answers through `sink` (the composition root builds one).
  pub trait ContextSpawner: Send { fn start(self: Box<Self>, sink: Arc<dyn ContextSink>) -> Box<dyn ContextService>; }
  ```
- `TerminalInfo` gains `pub context: Option<TerminalContext>` (`None` until the first answer).
- `Model::set_cwd(&mut self, t: TerminalId, cwd: String) -> bool`: whether the folder changed (the same reported path again is `false`).
- `Model::set_context(&mut self, t: TerminalId, ctx: TerminalContext) -> Option<ContextChange>`: `None` for an unknown terminal or an unchanged context. `first` when the previous was `None`. `repo_changed` when the repo id differs. `offer = Some(new git)` only when all hold: not `first`, the new repo is `Some(R)` and differs from the old repo, `t` is not a workspace's scratch terminal, and the holding workspace's `repo` (Task 2; treat as `None` until then) is not `Some(R)`.

- [x] **Step 1: Write the failing tests** in `context.rs` and `lifecycle.rs`'s test module (state as `close_terminal_records_session_and_persists` builds it; a helper `git(repo, worktree, branch) -> TerminalContext`):
  - `from_facts_keeps_the_git_fact`.
  - `set_cwd_reports_change`: first `true`, the same path `false`, another `true`.
  - `first_context_is_first_and_never_offers`: `Some(ContextChange { first: true, offer: None, .. })`.
  - `same_context_again_is_no_change`: `None`.
  - `branch_change_is_a_change_without_offer`: `repo_changed == false`, `offer == None`.
  - `worktree_change_in_same_repo_never_offers`.
  - `cd_into_another_repo_offers_once`: A, then B gives `offer == Some(B)`; B with another branch gives `None` offer; A again gives `Some(A)`.
  - `leaving_a_repo_does_not_offer`: A, then no git: `repo_changed`, `offer == None`.
  - `scratch_terminals_never_get_offers` (`toggle_scratch` builds one).
  - `unknown_terminal_is_ignored`.
- [x] **Step 2: Run** `cargo test -p jetty-core context set_cwd set_context`. Expected: compile errors (the types don't exist).
- [x] **Step 3: Implement** the Interfaces block. Update `TerminalInfo` literals in tests with `context: None`.
- [x] **Step 4: Run** `cargo test --workspace` (the server must still build). Name the counts.
- [x] **Step 5: Commit** `feat(jetty-core): terminal context types and context ports`.

### Task 2: Core workspace operations

**Files:**
- Create: `crates/jetty-core/src/lifecycle/workspaces.rs` (a child of `lifecycle`, like `windows.rs`, so it reaches `Model`'s private fields)
- Modify: `crates/jetty-core/src/model.rs` (`Workspace.repo`, `Workspace.renamed`), `crates/jetty-core/src/lifecycle.rs` (`mod workspaces;`; `create_workspace` fills the new fields; `set_context`'s offer rule now reads `Workspace.repo`; `two_windows()` moves from `lifecycle/windows.rs`'s tests into `lifecycle::test_support`, as the windows plan moved `w` and `spawned`), `crates/jetty-core/src/lib.rs` (re-export `WorkspaceDest`)

**Interfaces:**
- Consumes: Task 1.
- Produces:
  - `Workspace` gains `pub repo: Option<RepoId>` and `pub renamed: bool` (set by `rename_workspace`).
  - `pub enum WorkspaceDest { Existing(WorkspaceId), New, Repo }` (`Repo` = the repo workspace of the moved terminal, or of the tab's focused terminal).
  - In `impl Model` (`workspaces.rs`):
    ```rust
    pub fn workspaces(&self) -> impl Iterator<Item = &Workspace>;          // id order
    pub fn repo_workspace(&self, repo: &RepoId) -> Option<WorkspaceId>;
    pub fn create_repo_workspace(&mut self, git: &GitContext, now_unix: u64) -> WorkspaceId; // detached, empty, repo set, named per Smaller calls
    pub fn rename_workspace(&mut self, ws: WorkspaceId, name: String) -> Vec<Effect>; // trimmed; empty or unknown: no effects
    pub fn adopt_repo(&mut self, ws: WorkspaceId) -> Vec<Effect>;
    pub fn move_terminal_to_workspace(&mut self, t: TerminalId, dest: WorkspaceDest, now_unix: u64) -> Option<(WorkspaceId, Vec<Effect>)>;
    pub fn move_tab_to(&mut self, from: WorkspaceId, tab: TabId, dest: WorkspaceDest, now_unix: u64) -> Option<(WorkspaceId, Vec<Effect>)>;
    pub fn switch_window(&mut self, w: WindowId, to: WorkspaceId, now_unix: u64) -> Option<(Option<WindowId>, Vec<Effect>)>;
    pub fn switch_window_to_new(&mut self, w: WindowId, cwd: Option<String>, launch: Launch, now_unix: u64) -> Option<(WorkspaceId, Vec<Effect>)>;
    ```
  - Rules (the tests pin them):
    - `adopt_repo(ws)`: changes nothing unless `ws.repo` is `None`, `ws.terminals()` is exactly one terminal, that terminal's context has git repo `R`, and no workspace has `repo == Some(R)`. Then it sets `repo = Some(R)` and, unless `renamed`, the name (repo name, or `-2`, `-3`, … when taken). Effect: `WorkspaceChanged(ws)`.
    - `move_terminal_to_workspace`: `None` for an unknown terminal, a scratch terminal, a destination equal to the source, an unknown `Existing`, `Repo` without a git context, or a terminal that is the source's only terminal in its only tab. `Repo` uses `repo_workspace` or `create_repo_workspace`; `New` uses `create_workspace(None, Some(now))`. A terminal alone in its tab moves its tab (`take_tab`, appended, active). Otherwise it leaves its layout (focus moves as in `remove_from_layout`) and becomes a new last tab of the destination, active and focused, with no `custom_title`. Effects: `WorkspaceChanged` for both. No kill, no Recently closed record.
    - `move_tab_to`: `Existing` delegates to `move_tab_to_workspace` (index `None`); `New` to `move_tab_to_new_workspace`; `Repo` resolves through the tab's focused terminal. It refuses the source's only tab (the client asks first).
    - `switch_window(w, to)`: `None` when `w` shows nothing, `to` is unknown, or `to` is already `w`'s. A detached `to`: `w`'s current workspace is detached (as `detach_window` does: `detached_at`, scratch hidden, pushed on `detached`), and `to` is attached to `w` (as `attach_window_to`). A `to` shown in window `w2`: swap (D5): `to.shown_in = w`, `current.shown_in = w2`, both scratch terminals hidden, and it returns `Some(w2)`. Effects: `WorkspaceChanged` for both.
    - `switch_window_to_new`: detaches `w`'s current workspace, then `attach_window_to_new(w, cwd, launch)`.

- [x] **Step 1: Write the failing tests** in `workspaces.rs` (state: `test_support::two_windows()`, moved there first; run `cargo test -p jetty-core` after the move: same count, Failed: 0; set contexts with `set_context`):
  - `rename_workspace_trims_and_marks_renamed`: `"  build "` gives `"build"` and `renamed`; `""` and an unknown id give no effects.
  - `adopt_repo_names_a_fresh_workspace_after_its_repo`: name `"jetty"`, `repo == Some(R)`.
  - `adopt_repo_needs_one_terminal_and_a_free_repo`: two terminals: no change; another workspace already has `R`: no change; a second call: no change.
  - `adopt_repo_keeps_a_renamed_name`.
  - `repo_workspace_names_avoid_taken_names`: a workspace named `jetty` exists, so `create_repo_workspace` names the new one `jetty-2`.
  - `move_terminal_out_of_a_split_makes_a_tab`: the source tab keeps its other terminal (focused); the destination's new last tab is active and focused on `t`; `terminal(t)` still exists; no `KillTerminal`.
  - `move_lone_terminal_moves_its_tab` (the tab id survives).
  - `move_terminal_to_repo_creates_then_reuses_the_repo_workspace`: the first move creates a detached `jetty` workspace with `repo == Some(R)`; a second terminal in `R` goes to the same one.
  - `move_only_tab_is_refused` (terminal and tab variants): `None`, model unchanged.
  - `move_scratch_or_without_repo_is_refused`.
  - `switch_to_a_detached_workspace`: the old one is detached (`detached_at` set, scratch hidden, the next `attach_window` returns it); the new one shows in `w`.
  - `switch_to_a_workspace_shown_elsewhere_swaps`: returns `Some(w2)`; each window shows the other's former workspace.
  - `switch_to_unknown_or_current_is_refused`.
  - `switch_to_new_detaches_and_starts_one_tab` (one `SpawnTerminal` with the given cwd).
  - `offer_skips_a_terminal_already_in_its_repo_workspace` (completes Task 1's rule).
- [x] **Step 2: Run** `cargo test -p jetty-core workspaces`. Expected: compile errors.
- [x] **Step 3: Implement.** Factor the detach steps shared with `detach_window` into a private helper rather than copying them.
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-core): free-form workspace operations and repo workspaces`.

### Task 3: `jetty-context` crate and the git provider

**Files:**
- Create: `crates/jetty-context/Cargo.toml` (deps: `jetty-core`, `jetty-platform`, `tracing`, `thiserror`, `crossbeam-channel` (for Task 4); dev-deps: `tempfile`; `[lints] workspace = true`), `crates/jetty-context/src/lib.rs`, `crates/jetty-context/src/git.rs`, `crates/jetty-context/tests/git.rs` (real git), `crates/jetty-context/tests/fake_git.rs` (scripted fake gits)
- Modify: root `Cargo.toml` (`jetty-context = { version = "0.1.0", path = "crates/jetty-context" }` in `[workspace.dependencies]`; members already glob `crates/*`), `Cargo.lock`, `crates/jetty-platform/src/proc.rs` and `lib.rs` (`pub fn lower_thread_priority(nice: i32) -> io::Result<()>`: on Linux `rustix::process::setpriority_process(None, nice)`, which Linux applies to the calling thread only; a documented no-op elsewhere until those ports. Confirm `setpriority_process` in the locked rustix 1.1.6, `src/process/priority.rs:130`)

**Interfaces:**
- Consumes: Task 1's `ContextProvider`, `ContextFact`, `GitContext`, `Branch`, `RepoId`.
- Produces:
  - `pub struct GitConfig { pub program: PathBuf, pub timeout: Duration, pub env: Vec<(OsString, OsString)>, pub backoff_start: Duration, pub backoff_max: Duration, pub recheck: Duration, pub now: Arc<dyn Fn() -> Instant + Send + Sync> }` (`#[non_exhaustive]`), with `GitConfig::from_env() -> Self` (`git`, the constants above, `std::env::vars_os()`, `Instant::now`). Tests inject `env` (setting the test process's own environment is `unsafe` in edition 2024) and `now` (a fake clock), so back-off is tested without sleeping.
  - `pub struct GitProvider` with `GitProvider::new() -> Self` (`GitConfig::from_env()`) and `GitProvider::with_config(cfg: GitConfig) -> Self`. `impl ContextProvider for GitProvider` with `id() == "git"`.
  - `pub(crate) struct GitRunner` holds the wrapper rules: `fn run(&mut self, key: &str, cwd: &str, args: &[&str]) -> RunOutcome` with `enum RunOutcome { Output { code: i32, stdout: String }, Suspended, Unavailable, Failed }`. It is the only place that spawns.
  - `pub(crate) struct Discovery { git_dir: String, common_dir: String, worktree: Option<String> }`; `pub(crate) fn parse_rev_parse(stdout: &str) -> Option<Discovery>` (four or five lines: git dir, common dir, `true|false` bare, `true|false` inside work tree, then the toplevel when inside a work tree); `pub(crate) fn parse_head(bytes: &[u8]) -> HeadRef` with `enum HeadRef { Branch(String), Placeholder, Detached(String), Unknown }`; `pub(crate) fn repo_name(common_dir: &str) -> String`.
  - `watch(Git(g))` returns `<git_dir>/HEAD`, plus `<common_dir>/reftable/tables.list` when that file exists. `GitContext` carries no git dir, so the provider keeps a `HashMap<RepoId + worktree, git_dir>` from its discovery cache to answer `watch`.

Algorithm for `resolve(cwd)`:
1. A relative or empty `cwd` gives `None`.
2. A cache hit whose `<git_dir>/HEAD` is still readable skips to step 4. A miss or a stale entry runs the rev-parse call from D1 through `GitRunner` (Global Constraints, "Defensive git wrapper"). Exit 0, or exit 128 with at least four lines, is parsed with `parse_rev_parse`. Exit 128 with fewer lines (not a repo, `dubious ownership`) gives `None` as a normal answer. `Suspended`, `Unavailable`, `Failed` and unparsable output give `None` (`Failed` and unparsable output also start or extend the key's back-off). Logged at `debug`, except the one `info` line for a missing `git`.
3. Insert into the cache (cleared when it reaches 256 entries).
4. Read `<git_dir>/HEAD` (at most `MAX_HEAD_BYTES`). `Branch(x)` becomes `Branch::Named(x)` (strip `refs/heads/`; any other ref is kept without its leading `refs/`). `Detached(id)` becomes `Branch::Detached(first 7 chars)`. `Placeholder` runs `git rev-parse --abbrev-ref HEAD`: a branch name gives `Named`; `HEAD` runs `git rev-parse --short=7 HEAD` and gives `Detached`; exit 128 (an unborn branch) or anything else gives `Unknown`. `Unknown` stays `Unknown`.
5. Return `ContextFact::Git(GitContext { repo: RepoId::new(common_dir), repo_name: repo_name(&common_dir), worktree, branch })`.

- [x] **Step 1: Write the failing tests.**
  - Unit (`git.rs`): `rev_parse_output_parses` (the five-line form; the four-line bare form gives `worktree: None`; three lines give `None`); `head_parses` (`b"ref: refs/heads/main\n"` → `Branch("main")`; `b"ref: refs/heads/.invalid\n"` → `Placeholder`; 40 and 64 hex digits → `Detached`; `b"junk"` → `Unknown`; 5000 bytes → `Unknown`); `repo_names` (`"/x/jetty/.git"` → `"jetty"`, `"/x/proj.git"` → `"proj"`, `"/x/jetty/.git/modules/sub"` → `"sub"`, `"/"` → `"/"`).
  - Integration (`tests/git.rs`), with real `git` in a `tempfile::tempdir()`. Each test sets `user.name`, `user.email` and `init.defaultBranch=main` through `-c`, never global config. Use `std::fs::canonicalize` on the temp path, since the provider reports git's absolute paths:
    - `plain_repo_has_repo_worktree_and_branch`: from a subfolder: `repo_name == <dir name>`, `worktree == Some(<root>)`, `branch == Named("main")`.
    - `worktrees_share_one_repo`: after `git worktree add ../wt -b feat`, both folders give the same `RepoId` and different `worktree`; the branches are `main` and `feat`.
    - `submodule_is_its_own_repo`: `git -c protocol.file.allow=always submodule add <other repo> sub`, then commit. Inside `sub`: `repo_name == "sub"`, a `RepoId` different from the superproject's, `worktree == Some(<sub>)`.
    - `bare_repo_has_no_worktree`: inside `proj.git` (made with `git init --bare`): `repo_name == "proj"`, `worktree == None`. Inside a normal repo's `.git`: the same repo id as its worktree, `worktree == None`.
    - `detached_head_shows_short_id`: after `git checkout --detach`: `Detached` with 7 hex digits equal to `git rev-parse --short=7 HEAD`.
    - `unborn_branch_is_named`: a fresh `git init` with no commit gives `Named("main")`.
    - `reftable_branch_is_read`: `git init --ref-format=reftable` then a commit and `git switch -c topic`: `Named("topic")`. Skip with a printed reason if `git` is older than 2.45.
    - `branch_switch_is_seen_on_the_next_resolve`: resolve, `git switch -c other`, resolve again: `Named("other")` (the cache revalidates through `HEAD`).
    - `not_a_repo_is_none`: an empty temp dir gives `None`. The test first asserts the precondition, that `git -C <dir> rev-parse --git-dir` exits non-zero (the system temp dir is not inside a repo). Also `missing_folder_is_none`.
    - `watch_names_head`: the watch list contains `<git_dir>/HEAD`, which exists.
    - `a_known_folder_refreshes_without_spawning`: through a counting wrapper (`program` = a script that appends a line to a count file, then `exec git "$@"`): the second and third `resolve` of the same folder add no line; a `git switch` between them is still seen.
  - Fake gits (`tests/fake_git.rs`): shell scripts written into a temp dir and given as `GitConfig.program`, with `timeout` 300 ms and the fake clock:
    - `only_rev_parse_is_ever_run`: the counting wrapper logs its argv. Run the plain, detached, unborn and reftable scenarios; every logged invocation's subcommand (the first argument after the global options) is `rev-parse`.
    - `git_runs_with_a_clean_environment`: `env` contains `GIT_DIR=/bogus` and `GIT_WORK_TREE=/bogus`. The fake writes its environment, and whether reading stdin hits EOF at once, to a file, then prints valid output. Asserts: no `GIT_DIR` or `GIT_WORK_TREE`; `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`, `GIT_PAGER=cat`, `LC_ALL=C`; `HOME` kept; stdin at EOF; argv has `--no-pager`.
    - `git_runs_at_lower_priority`: in a thread that first calls `jetty_platform::lower_thread_priority(10)`, the fake reports its nice value (field 19 of `/proc/$$/stat`): `10`.
    - `hung_git_is_killed_and_reaped`: the fake writes its pid, then runs `exec sleep 30`. `resolve` returns `None` in under 1 s, and `/proc/<pid>` no longer exists (killed and reaped, not a zombie).
    - `crashing_git_gives_no_context_and_backs_off`: the fake runs `kill -SEGV $$`. The first `resolve` gives `None` and one spawn. Further resolves before 5 s on the fake clock spawn nothing. At +5 s exactly one more spawn; after a second failure, nothing until +10 s more. A fake that then succeeds resets the back-off.
    - `garbage_output_gives_no_context_and_backs_off`: exit 0 with random bytes, then with two lines: `None`, back-off as above.
    - `missing_git_gives_no_context_and_is_rechecked_later`: `program` = a path that doesn't exist. `None`; no further spawn attempt before 60 s on the fake clock; one at +60 s. One `info` log line in all (check with a test `tracing` subscriber, or record it as unchecked in the ledger if that needs a new dev-dependency).
    - `not_a_repo_is_not_a_failure`: a fake that exits 128 with no output: `None`, and the next resolve spawns again at once (no back-off).
    - `reftable_fallback_uses_abbrev_ref`: a fake that prints a valid discovery whose git dir holds a placeholder `HEAD` and answers `rev-parse --abbrev-ref HEAD` with `topic`: `Named("topic")`.
  - `jetty-platform` unit test `lower_thread_priority_affects_only_this_thread`: after the call in a spawned thread, `getpriority_process(None)` there is 10, and the test's main thread is unchanged.
- [x] **Step 2: Run** `cargo test -p jetty-context` and `cargo test -p jetty-platform lower_thread_priority`. Expected: compile errors.
- [x] **Step 3: Implement** to the algorithm and the wrapper rules. Use `std::process::Command` with `env_clear()` and then `GitConfig.env` minus `GIT_*` plus the fixed variables. Wait with `jetty_platform::PidFd::open(child.id())` and `wait_exit(timeout)`; on expiry, `send_signal(Signal::Kill)` and then `child.wait()`. Read stdout after exit (the output is small; cap the read at `MAX_GIT_OUTPUT`).
- [x] **Step 4: Run** `cargo test -p jetty-context` three times. Name the counts each time (real processes; any flake is a bug).
- [x] **Step 5: Commit** `feat(jetty-context): git context provider` (the commit body states: no new external dependency; runs only `git rev-parse`, under the defensive wrapper).

### Task 4: The context host thread

**Files:**
- Create: `crates/jetty-context/src/host.rs`
- Modify: `crates/jetty-context/src/lib.rs` (re-exports)

**Interfaces:**
- Consumes: Task 1's `ContextService`, `ContextSink`, `ContextSpawner`, `ContextKey`, `TerminalContext`; Task 3's provider (any `ContextProvider`).
- Produces:
  - `pub struct HostConfig { pub watch_poll: Duration, pub refresh_min: Duration }` (`Default` = 2 s and 1 s; `#[non_exhaustive]` with a `new(watch_poll, refresh_min)` constructor).
  - `pub struct HostSpawner` with `HostSpawner::new(providers: Vec<Box<dyn ContextProvider>>, cfg: HostConfig) -> Self`, implementing `ContextSpawner`. `start` spawns the thread `jetty-context`. If the spawn fails, it logs `warn` and returns a service that answers nothing.
  - `pub struct ContextHost` (returned boxed by `start`) implements `ContextService`. Sends never block and ignore a closed channel. `Drop` sends a stop message and joins the thread (bounded by the providers' timeouts).
- Behaviour, on the host thread:
  - It drains every queued message before resolving, and resolves each distinct folder once per drain.
  - `locate(Terminal(t), cwd)`: tracks `t` with that folder, resolves, and sends the result (always for a terminal's first result; later only when it differs from the last one sent).
  - `locate(Probe(id), cwd)`: resolves once, sends, does not track.
  - `refresh(t)`: resolves at once if the last resolve for `t` was at least `refresh_min` ago. Otherwise one resolve is due at last + `refresh_min`, and further refreshes before then add nothing.
  - Every `watch_poll` (only while some tracked terminal has watched files): `stat` each distinct watched file. A changed mtime (or a file appearing or vanishing) re-resolves every terminal that watches it.
  - `forget(t)`: stops tracking `t`.
  - When the thread starts, it calls `jetty_platform::lower_thread_priority(CONTEXT_NICE)`. A failure logs `debug` and carries on.
  - Each `resolve` runs inside `catch_unwind`. A panic logs `error` with the provider id and counts as no fact.
  - Providers run one at a time on this thread (`MAX_GIT_CHILDREN` = 1 follows from it). Never add a pool.
  - The thread waits with `select!` on the channel and a `default(timeout)` to the next due time. It never sleeps for synchronization.

- [x] **Step 1: Write the failing tests** in `host.rs`. The fake provider records each `resolve(cwd)` on a channel, answers from a `HashMap<String, ContextFact>`, can block on a gate channel, and can panic for one folder. The sink forwards to a channel. Use `recv_timeout` everywhere, never sleeps:
  - `locate_reports_the_providers_fact`.
  - `locate_for_a_probe_is_answered_once_and_not_tracked`: after a watched-file change, no second resolve for the probe.
  - `same_folder_burst_resolves_once`: the gate holds the first resolve; 30 `locate`s for 30 terminals in `/w` queue meanwhile; after the release, exactly 2 resolves in total and 31 answers.
  - `refreshes_are_coalesced_to_one_per_interval`: `refresh_min` 200 ms; 5 refreshes within 50 ms give exactly 2 resolves (one at once, one trailing) within 1 s.
  - `changed_watch_file_triggers_a_resolve`: `watch_poll` 50 ms on a temp file; `File::set_modified` to a new time causes one more resolve and, since the fake now answers differently, one more answer.
  - `unchanged_results_are_not_resent`.
  - `forget_stops_polling`.
  - `a_panicking_provider_does_not_kill_the_host`: the panicking folder gets `TerminalContext::default()`; a later `locate` for another folder is still answered.
  - `resolves_never_overlap`: the fake provider counts calls in flight (an `AtomicUsize` raised on entry and lowered on exit) and blocks briefly on a gate. With 10 terminals in 10 folders, the highest count seen is 1.
  - `drop_joins_the_thread`: after dropping the service, the fake provider (moved into the thread) is dropped too, observed through a channel closed in its `Drop`.
- [x] **Step 2: Run** `cargo test -p jetty-context host`. Expected: compile errors.
- [x] **Step 3: Implement.**
- [x] **Step 4: Run** `cargo test -p jetty-context` three times. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-context): context host thread with coalesced refreshes and file polling`.

### Task 5: Settings: window mode, auto workspace per repo, new-terminal target

**Files:**
- Modify: `crates/jetty-config/src/settings.rs` (`Settings` at `:222`), `crates/jetty-config/src/lib.rs` (re-exports)

**Interfaces:**
- Produces (all `#[non_exhaustive]`, `Clone, Copy, Debug, Default, PartialEq, Eq`, serde lowercase, each with `as_str`):
  - `pub enum NewTerminal { #[default] Tab, Window }`
  - `pub enum WindowMode { #[default] Window, Switcher }`
  - `pub struct WorkspaceSettings { pub window_mode: WindowMode, pub auto_per_repo: bool }` (`#[serde(default, deny_unknown_fields)]`)
  - `Settings` gains `pub new_terminal: NewTerminal` and `pub workspaces: WorkspaceSettings` (appended after `shell_integration`).

- [x] **Step 1: Write the failing tests** (in `settings.rs` tests, with its `write` helper):
  - `workspace_settings_default_to_window_mode_tabs_and_no_auto`.
  - `workspace_settings_parse`: `new_terminal = "window"\n[workspaces]\nwindow_mode = "switcher"\nauto_per_repo = true\n`.
  - Extend `bad_values_rejected` with `new_terminal = "pane"`, `[workspaces]\nwindow_mode = "tabs"`, `[workspaces]\nauto = true`.
- [x] **Step 2: Run** `cargo test -p jetty-config`. Expected: FAIL.
- [x] **Step 3: Implement.**
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-config): window mode, auto workspace per repo and new-terminal target settings`.

### Task 6: Wire changes (one `PROTO_VERSION` bump)

**Files:**
- Modify: `crates/jetty-protocol/src/messages.rs`, `crates/jetty-protocol/src/caps.rs`, `crates/jetty-protocol/src/lib.rs` (re-exports, `PROTO_VERSION`, its doc list), `crates/jetty-protocol/tests/golden.rs`, `crates/jetty-protocol/tests/external_construction.rs`

**Interfaces:**
- Produces. Every new type is `#[non_exhaustive]`, derives `Serialize, Deserialize, Clone, Debug, PartialEq` (plus `Eq, Default` where it can), and is appended after the existing items:
  ```rust
  pub enum BranchView { #[default] Unknown, Named(String), Detached(String) }
  pub struct ContextView { pub repo: String, pub repo_name: String, pub worktree: Option<String>, pub branch: BranchView }
  pub struct TerminalView { pub id: TerminalId, pub context: Option<ContextView> }  // shared with the agent plan (Global Constraints)
  pub struct WorkspaceView { /* existing */ pub terminals: Vec<TerminalView>, pub repo: Option<String> }
  pub struct WorkspaceSummary { pub id: WorkspaceId, pub name: String, pub shown: bool, pub repo: Option<String>, pub tabs: u32 }
  pub enum WindowModeView { #[default] Window, Switcher }
  pub struct ClientPrefs { pub window_mode: WindowModeView, pub auto_workspace_per_repo: bool }
  pub enum WorkspaceTarget { Existing(WorkspaceId), New, Repo }    // no Default
  pub enum ClientMsg { /* existing */
      /// The window's workspace preferences; sent once the handshake completes, and again when they change.
      SetPrefs(ClientPrefs),
      /// Show another workspace in this window (`Default` is ignored). A workspace shown elsewhere is swapped.
      SwitchWorkspace { to: AttachTo, launch: Option<LaunchSpec> },
      RenameWorkspace { workspace: WorkspaceId, name: String },
      MoveTabToWorkspace { tab: TabId, to: WorkspaceTarget },
      MoveTerminalToWorkspace { term: TerminalId, to: WorkspaceTarget },
  }
  pub enum ServerMsg { /* existing */
      /// Every workspace, sent on attach and whenever the list, a name, or what is shown changes.
      Workspaces(Vec<WorkspaceSummary>),
      /// `term` moved into another repo; offer to move it to that repo's workspace.
      RepoOffer { term: TerminalId, repo: String, repo_name: String },
  }
  ```
- Caps (`caps.rs`, enforced in `validate_client_msg` (`:137`) and `validate_server_msg` (`:186`)): workspace and repo names and branch names ≤ `MAX_TITLE` chars (256); repo ids and worktree paths ≤ `MAX_ARG` bytes (4096); `Workspaces` ≤ new `MAX_WORKSPACES = 1024` entries; `WorkspaceView.terminals` ≤ `MAX_LAYOUT_NODES` (2048); `SwitchWorkspace.launch` validated like `Launch`'s spec (reuse the existing spec check).
- `PROTO_VERSION` = main + 1, with one doc line: "- N: workspace list, switching, renaming and moves; per-terminal git context; client prefs; repo offers."

- [x] **Step 1: Write the failing tests:**
  - `golden.rs`: rename `proto_version_is_5` to `proto_version_is_N`. Pin `SetPrefs(ClientPrefs { window_mode: Switcher, auto_workspace_per_repo: true })`, `SwitchWorkspace { to: AttachTo::Workspace(7), launch: None }`, `MoveTerminalToWorkspace { term: 5, to: WorkspaceTarget::Repo }`, `ServerMsg::Workspaces(vec![<id 7, "jetty", shown, repo Some("/r/.git"), 2 tabs>])`, `RepoOffer { term: 5, repo: "/r/.git", repo_name: "r" }`, and a `Workspace` view with one `TerminalView { id: 9, context: Some(<branch Named("main")>) }`. Write the expected hex after reading postcard's output once, then check by hand: the first byte after the frame length is the variant index (expected 30 `0x1e`, 31 `0x1f`, 34 `0x22`; `ServerMsg` 11 `0x0b`, 12 `0x0c`, re-derived per Global Constraints), and postcard writes `Option` as `00`/`01`, strings as a varint length plus bytes, and enums as a varint index.
  - `caps.rs` tests: `workspace_caps_enforced` (a 257-char `RenameWorkspace` name rejected, 256 accepted; 1025 summaries rejected; a 4097-byte repo id in `ContextView` rejected); `switch_workspace_launch_is_validated` (an over-cap `launch` rejected).
  - `messages.rs` tests: round-trip every new variant and type.
  - `external_construction.rs`: build each new struct through `Default` and field assignment (proves `#[non_exhaustive]` usability from another crate).
- [x] **Step 2: Run** `cargo test -p jetty-protocol`. Expected: FAIL.
- [x] **Step 3: Implement.** The server's `command` match already routes unknown variants to `terminal_command`, which ignores them, and the UI's `handle` has a `_ => {}` arm (`app/session.rs:143`), so the tree builds without behaviour.
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-protocol): workspace list, moves and per-terminal context (proto N)`.

### Task 7: Context in the server

**Files:**
- Create: `crates/jetty-server/src/router/context.rs`, `crates/jetty-server/tests/context.rs`, `crates/jetty-server/tests/common/context.rs` (`FakeContext`)
- Modify: `crates/jetty-server/src/lib.rs` (`ServerConfig.context`, `pub struct NoContext`), `crates/jetty-server/src/router.rs` (field `context: Box<dyn ContextService>`, `RouterMsg::Context(ContextKey, TerminalContext)`, one arm in `handle`, one `forget` call in the `TermExited` arm and in `apply`'s `KillTerminal` arm, one `locate_terminal` call after a successful `spawn`, one in `observe_cwds` when `observe_cwd` returns `true`), `crates/jetty-server/src/router/commands.rs` (the `TermEvent::Cwd` arm calls `locate_terminal` when `set_cwd` returns `true`), `crates/jetty-server/src/router/launch.rs` (`on_command_event`: `self.context.refresh(t)` on `Prompt`, before the re-run handling), `crates/jetty-server/src/view.rs` (`terminals`, `repo`), `crates/jetty-server/tests/common/mod.rs` (`mod context;` and `context: Box::new(NoContext)` in the default config), `apps/server/Cargo.toml` (+ `jetty-context`), `apps/server/src/main.rs` (wires `HostSpawner::new(vec![Box::new(GitProvider::new())], HostConfig::default())`), `tools/jetty-drainbench/src/main.rs` (`context: Box::new(jetty_server::NoContext)`)

**Interfaces:**
- Consumes: Tasks 1, 4 (only through `ContextSpawner`), 6.
- Produces:
  - `ServerConfig.context: Box<dyn ContextSpawner>` (appended; rustdoc: "Resolves terminals' contexts; `NoContext` for none").
  - `pub struct NoContext;` implementing `ContextSpawner` with a service that does nothing.
  - In `router/context.rs`: `struct ContextToRouter { tx: Sender<RouterMsg> }` implementing `ContextSink` (a non-blocking send). `Router::locate_terminal(&self, t: TerminalId)` sends `locate(Terminal(t), known_cwd(t))` when a folder is known. `Router::on_context(&mut self, key: ContextKey, ctx: TerminalContext)` handles `Terminal(t)` with `model.set_context`; on `Some(_)` it refreshes the holding workspace (found through `wk.terminals()`) if it is shown. `Probe` answers are dropped until Task 9.
  - `Router::new` starts the service with `cfg.context.start(Arc::new(ContextToRouter { tx: tx.clone() }))` (it already receives `tx`).
  - `view.rs`: `pub(crate) fn context_view(ctx: &TerminalContext) -> Option<ContextView>`. `workspace_view` fills `terminals` with one `TerminalView` per `wk.terminals()` (tabs in order, then the scratch terminal) and `repo` from `wk.repo`.
  - `FakeContext` (tests): `FakeContext::new(map: HashMap<String, TerminalContext>) -> (FakeContext, FakeLog)`. Its service answers `locate` at once through the sink, from the map (missing → default). It records every `locate`/`refresh`/`forget` in `FakeLog` (an `Arc<Mutex<Vec<…>>>` with `wait_for(pred, timeout)`). An option `answer_probes: bool` (default `true`) is for Task 9.

- [x] **Step 1: Write the failing tests.**
  - `view.rs` unit `view_lists_every_terminal_with_its_context`: two tabs, a scratch terminal, one terminal with a git context: `terminals.len() == 3` in that order; only the one has `Some(ContextView { branch: Named("main"), .. })`; `repo == None`.
  - `tests/context.rs` (with `TestServer::start_with_config(|c| c.context = Box::new(fake))` and the `common::attach` helpers):
    - `context_reaches_the_workspace_view`: a `Launch` with `LaunchCwd::Path(<temp dir>)` mapped in the fake; a `Workspace` view arrives whose `terminals` hold that context.
    - `osc7_cd_updates_the_context`: in `/bin/sh`, `printf '\033]7;file://localhost%s\007' <mapped dir B>`; the fake logs a `locate` for B and the next view shows B's context. A second identical OSC 7 adds no `locate`.
    - `proc_observed_cd_is_located`: `cd <mapped dir>` in `/bin/sh` (no OSC 7) is located within 2 s (the 500 ms observation).
    - `prompt_requests_a_refresh`: `printf '\033]133;A\007'` logs a `refresh(t)` (unauthenticated marks still produce `Prompt`, `command.rs`).
    - `closing_a_terminal_forgets_its_context` and `an_exited_terminal_is_forgotten`.
- [x] **Step 2: Run** `cargo test -p jetty-server --test context` and `cargo test -p jetty-server view::`. Expected: compile errors.
- [x] **Step 3: Implement.** Do not change `tab_title`.
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts. (Nothing new runs per PTY read: context calls happen only on a folder change, a prompt or a context answer. Throughput is not measured in this plan.)
- [x] **Step 5: Commit** `feat(jetty-server): terminal context from the context host, in workspace views`.

### Task 8: Workspaces in the router

**Files:**
- Create: `crates/jetty-server/src/router/workspaces.rs`, `crates/jetty-server/tests/workspaces.rs`
- Modify: `crates/jetty-server/src/router.rs` (`Client.prefs: ClientPrefs`; field `sent_workspaces: Vec<WorkspaceSummary>`; `publish_workspaces()` called at the end of `apply`, after `attach` and after `remove_client`), `crates/jetty-server/src/router/commands.rs` (five `ClientMsg` arms, each one call into `workspaces.rs`), `crates/jetty-server/src/client.rs` (`LatestSlot.workspaces: Option<Vec<WorkspaceSummary>>`, `Outbox::workspaces(&self, list: Vec<WorkspaceSummary>)`, `take_into` emits `ServerMsg::Workspaces`), `crates/jetty-server/src/session.rs` (only if `take_into`'s caller needs it)

**Interfaces:**
- Consumes: Tasks 2, 6, 7.
- Produces in `router/workspaces.rs`:
  - `fn set_prefs(&mut self, w: WindowId, p: ClientPrefs)` (Task 9 adds a call to `maybe_adopt`).
  - `fn summaries(&self) -> Vec<WorkspaceSummary>` (from `model.workspaces()`; `shown = shown_in.is_some()`, `tabs` = tab count) and `fn publish_workspaces(&mut self)`: when the list differs from `sent_workspaces`, it is stored and given to every client with `Outbox::workspaces`. `attach` always gives the new client the current list.
  - `fn switch_workspace(&mut self, w, to: AttachTo, launch: Option<LaunchSpec>)`: `Workspace(id)` goes through `model.switch_window`, `NewWorkspace { cwd_from }` through `switch_window_to_new` (cwd as for `Attach`: `launch`'s path, else `cwd_from`'s `known_cwd`), and `Default` is ignored. Before applying, it sets `Client.workspace` for `w` and, on a swap, for `w2`, and notes the folders of the terminals leaving view (`observe_cwds`, as `detach` does).
  - `fn rename_workspace(&mut self, ws: WorkspaceId, name: String)`.
  - `fn move_tab(&mut self, w, tab: TabId, to: WorkspaceTarget)` and `fn move_terminal(&mut self, w, t: TerminalId, to: WorkspaceTarget)`: only for a tab or terminal of `w`'s workspace (`owned` for terminals). They call the model, then `deliver(w, dest, false)`.
  - `fn deliver(&mut self, w: WindowId, dest: WorkspaceId, follow: bool)`, per D6. `dest` shown in `w`: nothing. Shown in another window: `send(w, Notice { text: format!("Moved to {name}, open in another window.") })`. Detached: with `w`'s prefs in `Window` mode, `send(w, OpenWindow { workspace: dest })`; in `Switcher` mode with `follow`, `switch_workspace(w, AttachTo::Workspace(dest), None)`; otherwise nothing.
  - Helper `fn dest_of(t: WorkspaceTarget) -> WorkspaceDest` (wire to core).

- [x] **Step 1: Write the failing tests** in `tests/workspaces.rs`. State: two clients through `common::attach`; a detached workspace made by attaching a second client and closing it. `SetPrefs` is sent explicitly where a mode matters.
  - `workspace_list_reaches_every_client`: both clients get `Workspaces` with two entries, both `shown`.
  - `rename_workspace_updates_view_and_list`: the view's `name` and the list entry both change.
  - `switch_to_a_detached_workspace`: client A's next view has the detached workspace's id; the list shows A's old one with `shown == false`.
  - `switch_to_a_workspace_shown_elsewhere_swaps`: A and B each get a view of the other's former workspace; commands A then sends for B's old terminals are refused (as in `source_window_cannot_type_into_a_tab_it_gave_away`).
  - `switch_to_a_workspace_that_closed_is_ignored`: no view change, no panic.
  - `switch_to_new_workspace_starts_one_tab`.
  - `move_tab_to_a_workspace_shown_in_another_window`: B's view gains the tab; A gets the notice text exactly.
  - `move_tab_to_new_workspace_in_window_mode_opens_a_window`: A gets `OpenWindow` for a workspace in the list with `shown == false`.
  - `move_tab_in_switcher_mode_leaves_the_destination_detached`: no `OpenWindow`, no switch.
  - `move_pane_out_of_a_split`: the moved terminal keeps running (its next screen update arrives in the destination window after a switch).
  - `move_tab_of_another_window_is_ignored`: A naming B's tab or terminal changes nothing.
  - `client.rs` unit `workspaces_list_is_coalesced`: two `Outbox::workspaces` calls before the session reads produce one `ServerMsg::Workspaces`, the newer.
- [x] **Step 2: Run** `cargo test -p jetty-server --test workspaces` and `cargo test -p jetty-server --lib workspaces_list`. Expected: FAIL.
- [x] **Step 3: Implement.**
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-server): workspace list, switching, renaming and moves`.

### Task 9: Auto workspace per repo: adoption, offers, placement

**Files:**
- Create: `crates/jetty-server/tests/auto_workspace.rs`
- Modify: `crates/jetty-server/src/router.rs` (fields `next_probe: u64`, `pending_tabs: HashMap<u64, PendingTab>`), `crates/jetty-server/src/router/context.rs` (offers, adoption, probe answers), `crates/jetty-server/src/router/workspaces.rs` (`maybe_adopt`, `place_tab`), `crates/jetty-server/src/router/launch.rs` (`Router::launch`'s `NewTab` branch calls `request_tab` when the client's prefs have auto on), `crates/jetty-server/src/router/commands.rs` (`ReopenClosed` likewise), `crates/jetty-server/src/router/windows.rs` (`next_wake` includes the earliest `PendingTab` deadline; the loop in `run` calls `expire_placements`)

**Interfaces:**
- Consumes: Tasks 2, 7, 8.
- Produces:
  - `const PLACEMENT_WAIT: Duration = Duration::from_millis(250);`
  - `struct PendingTab { window: WindowId, workspace: WorkspaceId, cwd: Option<String>, what: PendingWhat, deadline: Instant }` with `enum PendingWhat { Launch(Launch), Reopen { session: SessionId, rerun: bool } }`.
  - `fn request_tab(&mut self, w, ws, cwd: Option<String>, what: PendingWhat, known: Option<TerminalContext>)`. With `known` (a `LaunchCwd::FromTerminal(src)` whose `src` has a context and whose `known_cwd` equals `cwd`), it places at once. Otherwise it allocates a probe id, stores the `PendingTab` and calls `context.locate(Probe(id), cwd)`. A `None` cwd places at once in `ws`.
  - `fn place_tab(&mut self, p: PendingTab, ctx: Option<TerminalContext>)`. The destination is the repo workspace of `ctx`'s git repo (`repo_workspace`, else `create_repo_workspace`), else `p.workspace` (if it still exists; otherwise the tab is dropped with a `warn` log). It creates the tab (`new_tab_with`, or `reopen_closed` for a reopen), seeds the new terminal with `ctx` through `set_context`, applies, then calls `deliver(p.window, dest, true)` if that window is still attached.
  - `fn expire_placements(&mut self)` places every pending tab past its deadline with `ctx = None`.
  - In `on_context`: a `Probe(id)` answer places its pending tab. A `Terminal(t)` change with `offer: Some(g)` sends `RepoOffer { term, repo, repo_name }` to the client holding `t` if that client's prefs have auto on. A `first` change calls `maybe_adopt` for the holding workspace.
  - `fn maybe_adopt(&mut self, ws: WorkspaceId)`: if the window showing `ws` has auto on, applies `model.adopt_repo(ws)`. `set_prefs` calls it for the client's workspace when auto turns on (the prefs may arrive after the first context).

- [x] **Step 1: Write the failing tests** in `tests/auto_workspace.rs`, with `FakeContext` mapping temp dirs A and B to repos `a` and `b`, and `SetPrefs { auto: true, mode }` sent first:
  - `first_window_adopts_its_repo`: attach with a launch in A; the view's `name == "a"` and `repo == Some(<a id>)`. Also with `SetPrefs` sent after the first context arrives.
  - `new_tab_in_the_same_repo_stays`.
  - `new_tab_in_another_repo_goes_to_that_repos_workspace`: `Switcher` mode, a `Launch` in B: the window's next view is a workspace named `b` holding the new tab; the list shows `a` detached.
  - `new_tab_in_window_mode_opens_a_window_for_a_new_repo_workspace`: `OpenWindow` for workspace `b`.
  - `new_tab_outside_any_repo_stays_in_the_current_workspace`.
  - `placement_falls_back_after_the_wait`: `answer_probes: false`; the tab appears in the current workspace between 250 ms and 1 s after the `Launch`.
  - `placement_after_the_window_left_still_creates_the_tab`: `answer_probes: false`, `Launch`, then `Detach` at once: after the wait, the detached workspace has two tabs.
  - `reopened_session_is_placed_by_repo`: close a terminal in B, switch back to `a`'s workspace, `ReopenClosed`: it goes to `b`.
  - `cd_into_another_repo_sends_one_offer`: the window starts in A, so its workspace adopts `a`. OSC 7 to B gives exactly one `RepoOffer { repo_name: "b" }`. A branch change in B (the fake's map changes, then `printf '\033]133;A\007'` for a refresh) gives none. OSC 7 back to A gives none, because the workspace is `a`'s. Then OSC 7 to B again gives a second offer (the repo changed again).
  - `move_to_repo_workspace_follows_in_switcher_mode`: `MoveTerminalToWorkspace { to: Repo }` for a split pane in B: the window switches to `b`, and the pane is a tab there.
  - `auto_off_never_places_or_offers`: prefs default (auto off): a `Launch` in B stays, a cd into B sends no `RepoOffer`, no adoption.
- [x] **Step 2: Run** `cargo test -p jetty-server --test auto_workspace`. Expected: FAIL.
- [x] **Step 3: Implement.**
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-server): auto workspace per repo with placement, adoption and move offers`.

### Task 10: Tab branch label and per-repo tint

**Files:**
- Create: `crates/jetty-ui/src/context.rs`
- Modify: `crates/jetty-ui/src/lib.rs` (`pub mod context;`, module doc line), `crates/jetty-ui/src/tabs.rs` (`tab_bar` at `:48` takes `decos: &[TabDeco]`; `draw_tab` at `:121` draws the stripe, the blended fill and the label; widths include the label), `crates/jetty-ui/src/app.rs` (field `tab_decos: Vec<TabDeco>`), `crates/jetty-ui/src/app/session.rs` (`set_workspace` at `:151` recomputes decorations), `crates/jetty-ui/src/app/view.rs` (`chrome` passes `&self.tab_decos`; a colour-scheme reload recomputes them)

**Interfaces:**
- Consumes: Task 6's `WorkspaceView.terminals`, `ContextView`, `BranchView`.
- Produces in `jetty_ui::context`:
  ```rust
  pub const TINT_SLOTS: [usize; 12] = [1, 2, 3, 4, 5, 6, 9, 10, 11, 12, 13, 14];
  pub const MAX_BRANCH_LABEL: usize = 24;
  pub fn fnv1a32(s: &str) -> u32;
  pub fn tint_slot(repo: &str) -> usize;                      // TINT_SLOTS[fnv1a32(repo) % 12]
  pub fn branch_label(b: &BranchView) -> Option<String>;
  #[derive(Clone, Debug, Default, PartialEq)] pub struct TabDeco { pub branch: Option<String>, pub tint: Option<Rgb> }
  pub fn tab_decos(ws: &WorkspaceView, palette: &[Rgb; 16], out: &mut Vec<TabDeco>); // one per tab, from its focused terminal (spec §5.2); reuses `out`
  ```
- Drawing: the tint stripe is 3 px wide at the tab's left edge, full height. The fill is the existing fill blended 0.12 toward the tint. The branch label follows the title after a gap of `PAD / 2`, in `visuals.weak_text_color()`, and counts in the width given to `tab_rows`. A tab without context draws exactly as today.

- [x] **Step 1: Write the failing tests** in `context.rs`:
  - `fnv1a_matches_reference_vectors`: `fnv1a32("") == 0x811c9dc5`, `fnv1a32("a") == 0xe40c292c`, `fnv1a32("foobar") == 0xbf9cf968`.
  - `tint_slot_is_stable_and_in_slots`: `tint_slot("a") == 5` (0xe40c292c mod 12 = 4; `TINT_SLOTS[4]` = 5); 100 random-looking ids all land in `TINT_SLOTS`.
  - `branch_labels`: `Named("main")` → `"main"`; a 30-char name → 24 chars plus `…`; `Detached("1a2b3c4d5")` → `"@1a2b3c4"`; `Unknown` → `None`.
  - `decos_follow_the_focused_terminal`: a tab with two terminals, only the unfocused one in a repo, gives no decoration; focus the other way gives the repo's tint (`palette[tint_slot(repo)]`) and branch.
  - `same_repo_tabs_share_a_tint_across_worktrees`: two tabs in two worktrees of one repo (same `repo`, different `worktree`) get equal tints.
  - `no_context_no_deco`.
  - Keep `tabs.rs`'s existing tests passing (`tab_rows` is unchanged).
- [x] **Step 2: Run** `cargo test -p jetty-ui context::`. Expected: compile errors.
- [x] **Step 3: Implement.** No allocation per frame: `tab_decos` runs in `set_workspace` and on a colour reload only.
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-ui): branch label and per-repo tint on tabs`.

### Task 11: Workspaces in the client: prefs, Workspace menu, switcher, rename, moves, palette

**Files:**
- Create: `crates/jetty-ui/src/workspaces.rs` (pure rules plus the switcher widget), `crates/jetty-ui/src/app/workspaces.rs` (the app's side: state, commands, rename dialog, prefs sync)
- Modify: `crates/jetty-ui/src/lib.rs`, `crates/jetty-ui/src/menus.rs` (new `Command` variants; a `Workspace` menu in `menu_bar` (`:105`), placed per the noun order (Terminal, Tab, Workspace, Window, View, Help) if the polish plan has landed it, else between View and Window; "Move to Workspace" in `tab_menu` (`:266`) and "Move Pane to Workspace" in `pane_menu` (`:290`); `MenuContext` (`:77`) gains `workspaces: &[SwitcherEntry]` and `window_mode`), `crates/jetty-ui/src/tabs.rs` (`tab_bar` passes `workspaces` to `tab_menu`), `crates/jetty-ui/src/palette.rs` (`PaletteContext` gains `workspaces: &[SwitcherEntry]` and `active_tab: Option<usize>`; `action_label` covers the new actions), `crates/jetty-ui/src/app.rs` (fields `workspaces: Vec<WorkspaceSummary>`, `switcher: Vec<SwitcherEntry>`, `sent_prefs: Option<ClientPrefs>`; `Dialog::RenameWorkspace { workspace, text }`; `ui()` (`:639`) calls `self.sync_prefs()` beside `self.pace()`), `crates/jetty-ui/src/app/session.rs` (`ServerMsg::Workspaces` arm; `reset` (`:71`) clears `sent_prefs`), `crates/jetty-ui/src/app/view.rs` (`chrome` draws the switcher left of the tab rows in `Switcher` mode), `crates/jetty-ui/src/app/commands.rs` (one arm delegating the new `Command`s to `app/workspaces.rs`; `open_palette` fills the new context fields), `crates/jetty-config/src/keys.rs` (`actions!` at `:39` gains `NewWorkspace => "new_workspace"` and `RenameWorkspace => "rename_workspace"`, both unbound by default), `apps/client/src/main.rs` (registers `WorkspaceSource` in `palette_sources`)

**Interfaces:**
- Consumes: Tasks 5, 6, 8.
- Produces in `jetty_ui::workspaces`:
  ```rust
  #[derive(Clone, Debug, PartialEq)] pub struct SwitcherEntry { pub id: WorkspaceId, pub name: String, pub here: bool, pub elsewhere: bool }
  pub fn switcher_entries(list: &[WorkspaceSummary], current: Option<WorkspaceId>) -> Vec<SwitcherEntry>; // server order
  pub fn prefs_of(s: &Settings) -> ClientPrefs;
  #[derive(Debug, PartialEq)] pub enum WorkspaceOutcome { Send(ClientMsg), OpenWindow(WorkspaceId), NewWindow, Notice(&'static str), Nothing }
  pub fn open_workspace(mode: WindowMode, id: WorkspaceId, entries: &[SwitcherEntry]) -> WorkspaceOutcome;
  pub fn new_workspace(mode: WindowMode, cwd_from: Option<TerminalId>, launch: Option<LaunchSpec>) -> WorkspaceOutcome;
  pub fn rename_message(workspace: WorkspaceId, text: &str) -> Option<ClientMsg>;   // trimmed; empty → None
  pub const IN_ANOTHER_WINDOW: &str = "That workspace is open in another window.";
  pub fn workspace_switcher(ui: &mut egui::Ui, entries: &[SwitcherEntry]) -> Option<Command>;
  pub struct WorkspaceSource;   // impl PaletteSource
  ```
  - `open_workspace`: the current workspace gives `Nothing`. `Switcher` mode gives `Send(SwitchWorkspace { to: AttachTo::Workspace(id), launch: None })`. `Window` mode gives `Notice(IN_ANOTHER_WINDOW)` for a workspace shown elsewhere and `OpenWindow(id)` for a detached one.
  - `new_workspace`: `Switcher` gives `Send(SwitchWorkspace { to: AttachTo::NewWorkspace { cwd_from }, launch })`; `Window` gives `NewWindow`.
  - `Command` gains: `NewWorkspace`, `RenameWorkspace`, `OpenWorkspace(WorkspaceId)`, `MoveTabToWorkspace(usize, WorkspaceChoice)`, `MovePaneToWorkspace(TerminalId, WorkspaceChoice)`, with `pub enum WorkspaceChoice { Existing(WorkspaceId), New }`.
  - The Workspace menu, in order: "New Workspace" (`Action::NewWorkspace`), "Rename Workspace…" (`Action::RenameWorkspace`), "Switch to Workspace ▸" (every entry; the current one checked; others shown elsewhere labelled "*name* (in another window)"), separator, "Move Tab to Workspace ▸" (the other workspaces, separator, "New Workspace"), "Move Pane to Workspace ▸" (same list, enabled when the focused pane is not the workspace's only terminal).
  - `WorkspaceSource` entries: "Switch to Workspace: *name*" → `OpenWorkspace(id)` for each workspace except the current one, and "Move Tab to Workspace: *name*" → `MoveTabToWorkspace(active, Existing(id))`. "New Workspace" and "Rename Workspace" come from `ActionSource` through the new actions.
  - App side (`app/workspaces.rs`): `fn sync_prefs(&mut self)` sends `SetPrefs(prefs_of(&self.settings))` once the connection is `Ready` and again whenever it differs from `sent_prefs` (covers reload and reconnect). `fn set_workspaces(&mut self, list)` recomputes `switcher`, which is also recomputed in `set_workspace` when the workspace id changes. `fn run_workspace_command(&mut self, c: Command)` carries out the outcomes: `OpenWindow` via `queue_window` (`app/windows.rs:105`), `NewWindow` via `Command::NewWindow`'s path, notices via `show_notice`. A move of the only tab uses `move_tab_outcome` (`app/commands.rs:895`) and shows `ONLY_ONE_TAB` (`:881`). A pane that is its workspace's only terminal shows the same notice. Moves send `MoveTabToWorkspace` or `MoveTerminalToWorkspace` with `WorkspaceTarget::{Existing, New}`.

- [x] **Step 1: Write the failing tests** in `workspaces.rs` (pure) and `keys.rs`/`palette.rs`:
  - `switcher_marks_here_and_elsewhere`.
  - `open_in_switcher_mode_sends_switch`, `open_current_does_nothing`, `open_in_window_mode_opens_a_window_for_detached`, `open_in_window_mode_names_another_window`.
  - `new_workspace_by_mode`.
  - `rename_message_trims_and_skips_empty`.
  - `prefs_follow_settings`.
  - `workspace_palette_entries`: the current workspace is not offered; labels are exact.
  - The existing `action_labels_cover_every_action` and `action_entries_list_every_action_with_its_shortcut` pass with the new actions; `keys.rs`: the new actions parse by name and have no default chord.
  - The `ClientApp` glue (menu drawing, the switcher widget, the dialog) has no unit test, like the rest of the app glue (#39). Record that in the ledger.
- [x] **Step 2: Run** `cargo test -p jetty-ui workspaces:: palette::` and `cargo test -p jetty-config keys`. Expected: FAIL.
- [x] **Step 3: Implement.** Menu items go through `menus.rs`'s `item`/`menu_button` (Global Constraints, menus). In `Switcher` mode the switcher sits left of the tab rows, and wrapped rows stay to its right.
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-ui): Workspace menu, switcher, renaming and moving tabs and panes between workspaces`.

### Task 12: The "Move to *repo* workspace" toast

**Files:**
- Create: `crates/jetty-ui/src/toast.rs`
- Modify: `crates/jetty-ui/src/lib.rs`, `crates/jetty-ui/src/app.rs` (field `toasts: Toasts`; `ui()` calls `self.draw_toast(ctx)` after `dialogs`), `crates/jetty-ui/src/app/session.rs` (`ServerMsg::RepoOffer` arm; `set_workspace` calls `toasts.retain_terminals`), `crates/jetty-ui/src/app/workspaces.rs` (`draw_toast`: an `egui::Area` anchored `RIGHT_BOTTOM` at offset (-12, -12) in a popup frame, showing the text, the button and a "×")

**Interfaces:**
- Consumes: Tasks 6, 9, 11.
- Produces in `jetty_ui::toast`:
  ```rust
  pub const TOAST_TIME: Duration = Duration::from_secs(8);
  #[derive(Clone, Debug, PartialEq)] pub struct RepoToast { pub term: TerminalId, pub repo_name: String, pub shown_at: Instant }
  #[derive(Default)] pub struct Toasts { /* one slot */ }
  impl Toasts {
      pub fn offer(&mut self, term: TerminalId, repo_name: String, now: Instant, auto_on: bool);
      pub fn visible(&self, now: Instant) -> Option<&RepoToast>;
      pub fn remaining(&self, now: Instant) -> Option<Duration>;
      pub fn dismiss(&mut self);
      pub fn retain_terminals(&mut self, live: impl Fn(TerminalId) -> bool);
  }
  pub fn toast_text(repo_name: &str) -> (String, String); // ("This terminal is now in {r}", "Move to {r} workspace")
  ```
- The button sends `MoveTerminalToWorkspace { term, to: WorkspaceTarget::Repo }` and dismisses. The app repaints after `remaining` (no continuous repaint).

- [x] **Step 1: Write the failing tests** in `toast.rs`:
  - `offer_shows_until_toast_time` (visible at +7.9 s, gone at +8 s).
  - `newer_offer_replaces_older`.
  - `offer_ignored_when_auto_is_off`.
  - `gone_terminal_clears_toast`.
  - `toast_copy`: `toast_text("jetty") == ("This terminal is now in jetty", "Move to jetty workspace")`.
- [x] **Step 2: Run** `cargo test -p jetty-ui toast::`. Expected: compile errors.
- [x] **Step 3: Implement.**
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-ui): offer to move a terminal to its new repo's workspace`.

### Task 13: New terminals as windows (`new_terminal = "window"`)

**Files:**
- Modify: `apps/client/src/main.rs` (`Args` at `:55` gains `profile: Option<String>`; `parse_args` (`:90`) accepts the hidden `--profile NAME`, only with `--new-workspace`; `window_command` (`:190`) passes it; `AppOptions.first_profile`), `crates/jetty-ui/src/app.rs` (`WindowTarget::NewWorkspace` gains `profile: Option<String>`; `AppOptions.first_profile: Option<String>`; `ProfileState::default_launch` uses the named profile when present, else the default), `crates/jetty-ui/src/app/windows.rs` (`new_window` (`:45`) takes `profile: Option<String>`), `crates/jetty-ui/src/app/workspaces.rs` (`fn new_terminal(&mut self, profile: usize)`), `crates/jetty-ui/src/app/commands.rs` (the `NewTab`/`NewTabWith` arm asks `new_terminal` first when the setting is `Window`)

**Interfaces:**
- Consumes: Task 5's `NewTerminal`.
- Produces: with `new_terminal = "window"`, `Command::NewTab` and `Command::NewTabWith(i)` queue a window launch `WindowTarget::NewWorkspace { cwd_from: <focused>, profile: Some(<profile name>) }`. The new process's first tab uses that profile (an unknown name falls back to the default profile, logged at `warn`).

- [x] **Step 1: Write the failing tests:**
  - `apps/client`: `parses_profile` (`--new-workspace --profile "Claude Code here"` gives `Some`; `--profile x` without `--new-workspace` is an error); `window_command_passes_the_profile`.
  - `app/windows.rs`: `new_window_carries_the_profile` (extends `new_window_queues_a_launch_on_a_new_workspace`).
  - `app.rs` or `profiles.rs`: `first_profile_selects_the_launch` (a named profile's `LaunchSpec`; an unknown name gives the default's).
- [x] **Step 2: Run** `cargo test -p jetty-client-app -p jetty-ui` (`jetty-client-app` is `apps/client`'s package at fccc12f). Expected: FAIL.
- [x] **Step 3: Implement.**
- [x] **Step 4: Run** `cargo test --workspace`. Name the counts.
- [x] **Step 5: Commit** `feat(jetty-ui): open new terminals as windows when new_terminal is window`.

### Task 14: Closing: rebase, gates, ADR, docs, issues

**Files:**
- Create: `docs/adr/NNNN-git-context-and-workspaces.md` (next free number at landing), `docs/user/workspaces.md`
- Modify: this plan (Results, Rulings ledger); `docs/engineering/standards.md` only if a rule changed

- [x] **Step 1: Rebase first** (specs-and-plans rule: before the closing task). Look for every other plan that touched the ⚠ files in the table above, and re-read both sides. Merge `TerminalView` and `WorkspaceView.terminals` with the agent plan if it landed (Global Constraints). Re-derive `PROTO_VERSION` and the variant numbers, then regenerate the golden bytes. Rebuild and run `scripts/check.sh`. Name the counts.
- [ ] **Step 2: Gate.** `scripts/check.sh` on the rebased tree is the only gate (Global Constraints). Name the counts in Results.
- [x] **Step 3: Write the ADR:** D1 (git CLI discovery plus a direct `HEAD` read, the defensive wrapper's rules, the evidence and alternatives), D2 (the context host thread), D3 (refresh triggers), D5 (swap), D6 (delivery table), D7 (placement waits), and the client prefs on the wire. For each alternative, write the evidence that would make it right instead.
- [x] **Step 4: Write `docs/user/workspaces.md`:** the three settings with exact TOML, what auto workspace per repo does and when the toast appears, the two window modes, how repos and worktrees are recognised, and that `git` must be installed.
- [ ] **Step 5: Draft issues (the owner files them).** For the performance wave (label `perf`): (a) measure the context thread's cost with 30 terminals: discoveries at server start and restore (estimated 30–60 ms in all, from about 0.94 ms per `git rev-parse`), prompt refreshes, and the 2 s file poll's effect on the idle-CPU gate; (b) re-run the drainbench and the latency gate on this plan's tree (router and UI changed; nothing new per PTY read by design); (c) check that tab decorations add no per-frame allocation (with #38). Feature follow-ups: a per-repo colour setting (D4); menu toggles for the three settings; context for detached workspaces' terminals that report no OSC 7 (they aren't observed while detached); a negative-result cache if git spawns in non-repo folders ever show in profiles; inotify instead of polling if the 2 s lag annoys (D3). Comment on #14 and #48 with what shipped (sha after landing).
- [ ] **Step 6: Commit** `docs: git context and workspaces ADR and user guide`. Land with `scripts/land.sh` and report the `land: LANDED <sha>` line.

## Results (as of 2026-12-07)

Branch `plan/v1-git-context`, first based on `main` a7174c9: 24 code commits (a7174c9..3839672) plus the docs commit.
The agent plan had not landed, so this plan created `TerminalView { id, context }`; `ClientMsg` 30–34 and `ServerMsg`
11–12 stand.

**Rebased onto `main` 4809a40 at landing** (36 commits: the serde_json bump and v1 polish plan A). The commit shas in
the table below are from before the rebase. What the rebase changed:
- `PROTO_VERSION` is 7: polish A took 6 for `CursorShape::Unset`. The golden bytes, `proto_version_is_7` and the
  About dialog's pinned "Protocol 7" follow.
- The tab bar's width cache (`TabBarCache`, polish A) is keyed on each tab's branch label as well as its title, so a
  branch change re-measures the tab (new test `cache_remeasures_when_a_branch_label_changes`, shown failing when the
  key ignored the label). The bar's inputs became `TabBarModel` (clippy's 7-argument limit), and the tab bar keeps
  polish A's top or bottom position with the switcher left of it.
- The Workspace menu is built as `menu_tree` entries in polish A's noun menu (D3), so menu mode reaches it: New
  Workspace, Rename Workspace…, Switch to Workspace (`w`), Move Tab and Move Pane to Workspace, then polish A's Scratch
  Terminal (`s`) and Promote Scratch to Tab (`p`), whose letters are unchanged. A move that cannot happen shows a
  note in its submenu instead of a disabled submenu. New tests: `switch_to_workspace_lists_every_workspace_and_marks_this_one`
  and `move_to_workspace_offers_the_others_then_a_new_one`, shown failing before the entries existed; the letters
  snapshot pins the new entries.
- New Tab under `new_terminal = "window"` goes through polish A's launch queue, and its window starts in the
  keyboard's terminal's folder, as New Tab does after polish A (D20), not the focused pane's. ADR: `docs/adr/0028-git-context-and-workspaces.md` (renumbered from 0018, #174)
(0018 is the next free number on `main`; the unlanded `plan/rio-vt-adr` also uses 0018, so whichever lands second
renumbers). User guide: `docs/user/workspaces.md`. `docs/engineering/standards.md` is unchanged: no rule changed
(§1.2 already names `context/`, §1.4 already puts context off the hot path).

**What shipped, by task** (commit ranges from the execution ledger):

| Task | Commits | What |
|---|---|---|
| 1 | a7174c9..343c292 | Core context types (`RepoId`, `Branch`, `GitContext`, `TerminalContext`, `ContextChange`), the four context ports, `TerminalInfo.context`, `set_cwd -> bool`, `set_context` with the offer rule. |
| 2 | 343c292..c7eeb09 | Free-form workspace operations: rename, adopt, repo workspaces, move terminal or tab, switch (detach or D5 swap), switch to new. |
| 3 | c7eeb09..7cbe3ec | `jetty-context` crate, `GitProvider` under the defensive wrapper, `lower_thread_priority`; fix round: a linked worktree's own reftable stack is watched (F3-1), `MAX_GIT_CHILDREN`, the hung-git test flake. |
| 4 | 7cbe3ec..f72f8e6 | The `jetty-context` host thread: per-drain dedup, coalesced refreshes, 2 s watch poll, `catch_unwind`, nice 10. |
| 5 | f72f8e6..2edb526 | Settings `new_terminal`, `[workspaces] window_mode`, `auto_per_repo`. |
| 6 | 2edb526..37dec38 | Wire: `PROTO_VERSION` 6, five `ClientMsg` and two `ServerMsg` variants, `TerminalView`, caps; fix round: every new cap shown failing. |
| 7 | 37dec38..4e3d325 | Context in the server: `ServerConfig.context`, `NoContext`, locate on spawn and folder change, refresh on prompt, forget on kill and exit, context in workspace views. |
| 8 | 4e3d325..e59314e | Workspace list, switching, renaming and moves in the router; D6 delivery. |
| 9 | e59314e..3b2f97d | Auto workspace per repo: placement with the 250 ms wait, adoption, repo offers; fix round: adoption on auto off→on only, first-context adoption test, a fallback placement never pulls the window back. |
| 10 | 3b2f97d..af2c55f | Branch label and per-repo tint on tabs; fix round: mutation evidence for every test. |
| 11 | af2c55f..f1fdd97 | Workspace menu, switcher, rename dialog, tab and pane moves, palette entries, prefs sync; fix round: one shared rename dialog, unchanged names are not renames, switch entries enabled per the brief, switcher name fallback. |
| 12 | f1fdd97..ce25db0 | The "Move to *repo* workspace" toast. |
| 13 | ce25db0..b67ce54 | `new_terminal = "window"`: New Tab opens a window running the profile; fix round: one delegating arm, a tested pure `new_terminal_target`. |
| Final review fixes | b67ce54..3839672 | Git-derived names cut to the wire caps (`MAX_WORKSPACE_NAME`); Ruling R7; protocol doc corrections and an exhaustive branch check; toast repaint on dismiss and its copy built once per offer. |
| 14 | this commit | ADR 0018, `docs/user/workspaces.md`, these Results and the Rulings ledger. |

**Gate.** Before the rebase (a7174c9 base): Passed: 885, Failed: 0, Ignored: 6 (50 "test result" lines); `cargo deny`
failed on RUSTSEC-2026-0649 and -0650 (serde_json 1.0.154), which reproduced on `main` a7174c9. `main` 65669e0 bumped
serde_json to 1.0.157. After the rebase onto 4809a40, `bash scripts/check.sh`: fmt ok, clippy ok, `cargo test
--workspace` Passed: 1021, Failed: 0, Ignored: 6 (sum of 51 "test result" lines), `cargo deny check` "advisories ok,
bans ok, licenses ok, sources ok", exit 0.

**NOT MEASURED.**
- No GUI run: the switcher's layout beside wrapped tab rows, the tint and label drawing, the toast's placement over a
  modal, and the rename dialog are unseen. The app glue has no unit tests (#39).
- No performance measurement (owner decision, features first): no drainbench, latency gate, idle-CPU or memory run;
  the context thread's cost with 30 terminals is an estimate (draft issues below).
- `cargo test -p jetty-server` passed three times in a row in the final fix wave (Passed: 145, Failed: 0 each);
  `jetty-platform socket::tests::stale_socket_is_replaced` (#40) failed once during Task 10's gate and passed on rerun.

**For the owner.** "refactor(jetty-ui): New Tab as a window is one delegating arm…" (b8be4a6 before the rebase) was
committed before its gate passed (a clippy single-arm match) and is fixed by the next commit, "fix(jetty-ui): use if
let for the new terminal target". The rebase also leaves intermediate commits that are not each gated (for example,
the protocol bump to 7 updates the About dialog's pinned literal only in the tab decoration commit); only the tip ran
the gate. After landing, comment on
#14 and #48 with what shipped and the landed sha.

**Draft issues (the owner files them; label in brackets).**
- [perf] **Measure the context thread's cost with 30 terminals:** discoveries at server start and restore (estimated
  30–60 ms in all, from about 0.94 ms per `git rev-parse`), prompt refreshes, and the 2 s watch poll's effect on the
  idle-CPU gate.
- [perf] **Re-run the drainbench and the latency gate on this plan's tree** (router and UI changed; nothing new per PTY
  read by design). Links #3 and #51.
- [perf] **Per-frame allocation in the tab bar and switcher (with #38):** check tab decorations add none; the switcher's
  `selected_text` allocates a `String` per frame; the branch label's `text_width` and `painter.text` run per decorated
  tab per frame; cache label widths with the decorations.
- [perf] **Redundant context work per new terminal:** `set_cwd` counts `Observed(p)` → `Reported(p)` of the same path
  as a change (two locates per new integrated terminal; the host drops the duplicate answer); `observe_cwds` →
  `locate_terminal` → `known_cwd` reads `/proc` a second time; the locate after a spawn reads `/proc` though
  `SpawnTerminal` carries the folder. Pass the folder in hand and compare paths in `set_cwd`.
- [perf] **Negative-result cache for folders outside any repo,** if git spawns there ever show in profiles (every
  lookup there spawns `git` today).
- [feature] **Per-repo colour setting** (D4: today two repos share a tint with probability 1/12).
- [feature] **Menu toggles for `new_terminal`, `window_mode` and `auto_per_repo`** (file-only today).
- [feature] **Context for detached workspaces' terminals that report no OSC 7:** the `/proc` observation runs only for
  shown terminals, so their context goes stale while detached.
- [feature] **inotify instead of the 2 s watch poll** (D3), if the lag after an external branch switch annoys.
- [bug] **The scratch terminal blocks adoption and offers:** `adopt_repo` counts the scratch terminal
  (`Workspace::terminals()` includes it) but `alone_in` does not, so a lone terminal whose window has started its
  scratch, entering a repo with no workspace, gets neither adoption nor an offer.
- [bug] **The discovery cache misses a new repo inside a known one:** after `git init` or a submodule checkout in a
  subfolder already looked up, the subfolder keeps the outer repo until the 256-entry cache clears.
- [bug] **`watch` may name the wrong `HEAD`:** `git_dirs` is keyed by `(RepoId, worktree)`, so a bare repo's or the
  main `.git`'s git dir and a linked worktree's git dir can both be `(repo, None)`.
- [bug] **Context host timing edges:** the trailing refresh's due time comes from the drain time, so after a slow drain
  it can run less than `refresh_min` after its coalesced resolve (fix: `due = max(due, started + refresh_min)`, with a
  gated test); `HostConfig::new(Duration::MAX, …)` overflows `Instant + Duration`; `push` vs `push_once` with
  `refresh_min` 0.
- [bug] **`ContextHost::drop` joins while a drain's jobs run:** up to three 2 s timeouts per job, and a `stat` on a hung
  NFS mount blocks. Check a stop flag between jobs or bound the join.
- [bug] **A new tab can be placed by a stale context:** `known_context` can be stale against the `/proc` folder, so a
  new tab goes to the old repo's workspace.
- [bug] **Toast edges:** drawn at `Order::Foreground`, it may overlap an open modal; it stays if auto is turned off
  while it shows.
- [bug] **Notice copy for auto placement:** `deliver`'s "Moved to *name*, open in another window." is also sent for a
  new tab that auto placement created in a workspace another window shows; nothing was moved.
- [chore] **Context host tests:** the panic test swaps the process-global panic hook without a restore guard; move
  `host.rs`'s tests (about 870 lines in all) to `host/tests.rs`; add tests for a same-drain locate plus refresh (one
  trailing resolve) and a trailing refresh surviving a poll resolve; document the baseline-mtime race for a newly
  watched file.
- [chore] **Router test gaps:** `closing_a_terminal_forgets_its_context` can't tell the `KillTerminal` forget from the
  `TermExited` forget; no tests for moving the only tab, moving to an `Existing` workspace that closed, or window mode
  with an existing detached destination (`OpenWindow`); `next_wake`'s placement term is untested (the busy poll masks
  it).
- [chore] **Split `router/workspaces.rs`** (about 436 lines): placement into `router/placement.rs`.
- [chore] **Split `Router::command` and `ClientApp::run`** (both under `#[expect(clippy::too_many_lines)]`, rulings R5
  and R6); fold in the `ClientApp::new` tuple-let and the side-effecting `if self.new_terminal(&cmd)` match guard.
- [chore] **`wire_name` in `jetty-server` `view.rs` duplicates `jetty-core`'s `cut_chars`.**
- [docs] **Spec §7.7 against Ruling R7:** the spec says any `cd` into a different repo shows the toast; under R7 a lone
  terminal adopts or gets nothing. Update the spec if the owner confirms R7.
- Not a new issue: the `stale_socket_is_replaced` flake is #40 (add this branch's occurrence there). The serde_json
  advisories are the landing blocker above (`plan/deps-serde-json`), not a new issue unless that branch stalls.

## Rulings ledger

Deviations from this plan, each with the reason and the cost if wrong.

| # | Ruling | Why | Cost if wrong |
|---|---|---|---|
| R1 | Line-number drift at a7174c9 (+1 in core, about +10 in the router) is not a pre-flight mismatch. | Every symbol and signature matched. | None. |
| R2 | Task 9's `expire_placements` call is in `Router::run` in `router.rs`; `next_wake` stays in `router/windows.rs`. | The plan put `run` in `router/windows.rs`; it is in `router.rs`. | A one-line move. |
| R3 | `jetty-context` takes `tracing-subscriber` (a workspace dependency, already in the lockfile) as a dev-dependency to check the one `info` line for a missing `git`. | The plan allowed it if no new crate entered the lockfile. | Drop the dev-dependency and record the check as unchecked. |
| R4 | The Workspace menu sits between View and Window. | The polish plan's noun order has not landed; Task 11's fallback. | Reorder one line. Superseded at the rebase: polish A landed the noun order, and the Workspace menu is its noun menu. |
| Task 2 | `adopt_repo` keeps the brief's literal "exactly one terminal", which counts the scratch terminal. | The brief's wording. | A window that opened its scratch before its first context never adopts (draft issue; R7 made it also miss the offer). |
| F3-1 | `watch` also lists `<git_dir>/reftable/tables.list`, not only `<common_dir>/reftable/tables.list`. | A linked reftable worktree keeps its `HEAD` in its own git dir's stack, so the plan's list missed its branch switches; spec §7.7 wants the worktree's branch right. | One extra `stat` per poll. |
| F3-2 | `MAX_GIT_CHILDREN` (1) is a named constant though the plan's exact-constants list omitted it. | A gap in the plan's list; the wrapper rules name it. | None. |
| F3-3 | `hung_git_is_killed_and_reaped` waits for the fake's pid file instead of assuming 300 ms is enough. | The plan says any flake in the real-process tests is a bug. | None. |
| Task 6 | A fix round showed every new cap and round-trip check failing by mutation. | Core rule: show every new check failing once. | None. |
| R5 | `Router::command` carries `#[expect(clippy::too_many_lines)]` (provisional, owner to confirm). | Splitting it by noun touches router code the agent and performance plans also edit. | One attribute to remove; the split is a draft issue. |
| Task 9 | `set_prefs` adopts only when auto turns on (the brief), not on every `SetPrefs`; a fallback placement after the window switched away never switches it back. | The brief's wording; D7's "never jumps" makes the pull-back a spec gap. | None. |
| Task 10 | A fix round showed five of six tests failing by mutation. | Same rule as Task 6. | None. |
| R6 | Task 11's clippy-forced restructuring: a `WorkspacesUi` field, `ShotState::new`, `tab_panel()` split from `chrome`, and `#[expect(clippy::too_many_lines)]` on `ClientApp::run` beside its one delegating arm (provisional, owner to confirm). | Same reasoning as R5. | Small refactors; joins the split-dispatchers draft issue. |
| Task 11 | In the fix round: an unchanged name is not a rename (no `RenameWorkspace`, and no `renamed` flag that would keep the repo's name off it at adoption); "Switch to Workspace" entries for a workspace in another window stay enabled so the notice fires, as the brief lists; the switcher falls back to the view's name before the list arrives. | The brief's wording; menu and palette agree. | Small UI behaviour. |
| R7 | No offer for a terminal alone in its workspace (one tab holding only it; the scratch terminal does not count), and adoption runs on a lone terminal's every repo change, not only its first context (awaiting owner confirmation). | The final review found the toast offering a move the server refuses in the common case; a window opened in `~` that `cd`s into a project now adopts it. This widens the smaller call "first terminal's first context" and departs from spec §7.7's "any `cd`". | A lone-terminal window is renamed after a `cd` into a repo (the user can rename it; a workspace adopts at most once); a lone terminal leaving its adopted repo for another gets neither adoption nor an offer. |

**Deviations from the plan's text.**
- Task 2: `switch_window_to_new` also emits `WorkspaceChanged` for the old workspace; `take_tab` is `pub(super)`;
  `move_tab_to` with `New` goes through `create_workspace` (equivalent).
- Task 4: `CONTEXT_NICE` lives in `host.rs` (`pub(crate)`).
- Task 6: workspace names are capped in the `Workspace` and `Workspaces` messages too (beyond the brief).
- Task 8: reference parameters (clippy); `dest_of` returns `Option` (`WorkspaceTarget` is `#[non_exhaustive]`); no
  extra publish after `remove_client` (detach's `apply` publishes); a shared `new_workspace_cwd` helper.
- Task 9: `Router::next` also checks `pending_tabs.is_empty()`; the always-true `known_cwd == cwd` check was dropped.
- Task 11: `cut_name` lives in `menus.rs`; `workspace_switcher` takes a `name` parameter.
- Task 13: `default_launch` is unchanged and `ProfileState::first_launch` serves the first window only, so restarts and
  New Workspace don't replay a one-off profile; `WindowTarget` lost `Copy`.
- Final review: `jetty_core::MAX_WORKSPACE_NAME` (256) caps workspace names in the model, pinned at compile time to be
  at most `MAX_TITLE`; a repo id or worktree over `MAX_ARG` gives no context on the wire.
