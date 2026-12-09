# UI Feedback Round Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship the owner's 2026-12-09 feedback round:
- readable workspace names;
- one card per workspace in the Overview;
- higher-contrast tabs;
- a preview that resizes its terminal while you type in it;
- Overview clicks that do what they should;
- single window mode.

**Architecture:**
- **Names.** `jetty-core` gains a pure name generator seeded by the server.
- **Overview cards and tabs.** Card and tab colours are new derived `ChromeColors` fields. Cards are painted per row
  from a "card part" computed with each row's text, so the virtualised list stays as it is.
- **Preview resize.** The window that owns a terminal decides its size. A preview's resize is accepted from the
  previewing window. When it lets go, the server sends one release notice to the owning window, which sends its size
  again. The server stores no sizes.
- **Single window mode.** A third `window_mode` value. It is enforced at the client's window-launch queue, at the
  server's window deliveries, and through a new attach kind that hands a fresh launch to the window used most
  recently.
- **Protocol.** Every wire change goes into one bump, 16 → 17.

**Tech Stack:** Rust 1.100, edition 2024; eframe/egui/egui-wgpu 0.38.0; postcard 1; crossbeam-channel 0.5. No new
dependency.

**Spec:** `docs/superpowers/specs/2026-12-09-ui-feedback-design.md` (read it first; it wins where this plan is
silent). **Binding:** `docs/engineering/standards.md`, ADR-0006 (vocabulary), ADR-0011 (the router never blocks),
ADR-0012 (append-only wire), ADR-0014 (one client process per window), ADR-0021 (Overview, previews), ADR-0028
(workspaces), ADR-0029 (protocol versions from 1.0).

## Global Constraints

- This round ships before v1.0 is tagged. Every wire change goes into **one** bump of `PROTO_VERSION` from 16 to 17.
  `SUPPORTED_PROTOS` stays a single version. Nothing needs a fallback for a version-16 server.
- Wire changes **append** variants only (ADR-0029). No field is added to an existing message or nested type.
- `jetty-core` stays pure: no OS randomness, no clock. The seed is passed in.
- No separator lines, accent bars or stripes in new chrome. Use fills and space.
- Settings defaults don't change. `window_mode` stays `"window"`, and `open_for_agents` stays `true`.
- Every task leaves `scripts/check.sh` passing. Name the counts ("Passed: N, Failed: 0"). Show every new test failing
  once before it passes.
- GUI checks run sandboxed and never touch the owner's live Jetty:
  - launch with `XDG_RUNTIME_DIR`, `XDG_STATE_HOME` and `XDG_CONFIG_HOME` set to new temp dirs (0700), and
    `WAYLAND_DISPLAY` set to the absolute socket path;
  - take screenshots on X11 (`env -u WAYLAND_DISPLAY DISPLAY=:0`);
  - stop only processes whose `/proc/<pid>/environ` shows the sandbox's `XDG_RUNTIME_DIR`.
- Conventional Commits scoped by crate. Stage by path. Don't land: the owner lands.

## Review Focus

1. **A held terminal changes hands mid-hold.** The previewing window holds a terminal's size and then:
   - its owning window closes;
   - its tab moves to another window;
   - the terminal exits.

   Expected: no stale hold. The release goes to the terminal's owner at release time, or to no one. A terminal that
   has exited sends nothing. *Pinned in Task 6* (`hold_follows_the_owner_at_release`,
   `exited_terminal_clears_its_hold`).
2. **Two windows type into the same preview.** Expected: the latest resize wins and becomes the holder. A release
   from the window that is no longer the holder sends nothing. *Pinned in Task 6*
   (`a_release_from_a_former_holder_is_ignored`).
3. **The Overview closes or the connection drops while the preview holds a terminal of this window.** Expected: the
   pane gets its real size again on the next frame, and after a reconnect nothing is held. *Pinned in Task 7*
   (`closing_the_overview_restores_the_pane_size`, `reconnect_forgets_the_hold`).
4. **Every generated name is taken, or the user renamed a workspace to a name the generator would pick.** Expected:
   still a unique name within `MAX_WORKSPACE_NAME`, and the call always returns. *Pinned in Task 3*
   (`names_stay_unique_when_the_lists_are_exhausted`).
5. **Single window mode when the window used most recently is an Overview-only window, or when no window is open.**
   Expected:
   - with an Overview-only window, a fresh launch attaches that window to the requested workspace instead of opening
     a second window;
   - with no window, the launch opens one as today.

   *Pinned in Task 9* (`handoff_attaches_an_overview_only_window`, `handoff_without_a_window_attaches_normally`).

---

### Task 0: Pre-flight

**Files:** none changed.

- [ ] **Step 1: Check the plan's claims against the tree.** For each one, record true or false in the ledger. A false
  claim that a later task depends on: stop and report it.
  - `PROTO_VERSION` is 16 (`crates/jetty-protocol/src/lib.rs`).
  - `free_workspace_name` is at `crates/jetty-core/src/lifecycle.rs` and is called only from `create_workspace`.
  - The router builds its model with `Model::new(recent)` (`crates/jetty-server/src/router.rs`).
  - `Reach::{Workspace, Shown}` exist, and `ClientMsg::Resize` uses `Reach::Workspace`
    (`crates/jetty-server/src/router/commands.rs`).
  - `crates/jetty-server/tests/overview.rs` has `preview_never_resizes`.
  - The pane pass sends resizes through `Resizes::changed` (`crates/jetty-ui/src/term_view.rs`) from `pane_widgets`
    (`crates/jetty-ui/src/app/view.rs`), and that pass also runs while the Overview is open.
  - `Router::last_focused_window()` exists (`crates/jetty-server/src/router/observers.rs`).
  - Every window the client opens goes through the launch queue (`WindowsUi::queue`, `new_window` and
    `ClientApp::queue_window` in `crates/jetty-ui/src/app/windows.rs`). List any other place that calls
    `open_window`.
  - Every `match` on `WindowMode` and `WindowModeView`, with file and line: `grep -rn "WindowMode" crates apps`.
- [ ] **Step 2: Baseline gate.** Run `scripts/check.sh`. Expected: it passes, and you record the counts. A failure
  that reproduces at `git merge-base main HEAD` is pre-existing: file it and go on.

### Task 1: Reproduce the Overview click problems

**Files:** none in the tree. Write the sandbox launcher in the session scratch directory.

- [ ] **Step 1: Build and launch a sandboxed Jetty** (see Global Constraints) with two windows and one detached
  workspace. Each workspace has at least two tabs, one tab split into two panes.
- [ ] **Step 2: Try each case** from both kinds of Overview: the overlay in a workspace window, and an Overview-only
  window (`jetty --overview`). Record what happens against spec §6:

  | Case | Expected |
  |---|---|
  | single click, terminal in this window, another tab | preview only, tab behind unchanged |
  | double-click workspace, this window | Overview closes |
  | double-click workspace, other window | that window raised |
  | double-click workspace, detached | new window opens on it |
  | double-click terminal, this window, another tab | tab switched, Overview closes |
  | double-click terminal, other window, not its active tab | that window raised, tab switched |
  | double-click terminal, detached workspace | new window on the workspace, tab switched |
  | the last two from an Overview-only window | as above; the Overview-only window becomes or closes per `actions.rs` |

- [ ] **Step 3: File one `bug` issue per case that fails**, giving what you did, what was expected and what
  happened (`gh issue create --label bug`). Give the owner a launcher script for any case that needs a real pointer.
  Record in the ledger each case that passes, each that fails (with its issue number), and each NOT MEASURED (with
  the reason).
- [ ] **Step 4: Note the cause of each failure.** Read the code path; don't fix it yet. Task 10 fixes them after the
  window-mode work, which touches the same paths.

### Task 2: The window title follows every name change

**Files:**
- Test: `crates/jetty-ui/src/app/` tests beside the title code added in 486bca8 (`app/view.rs`, which calls
  `WindowTitle::update`)

The title code shipped. This task only proves it follows a rename, a workspace switch and repo adoption, which each
arrive as a new `WorkspaceView` name.

- [ ] **Step 1: Write the tests.** State: a `ClientApp::for_test()` showing a workspace (`app/test_support.rs`
  `show`). Assert on the title that `WindowTitle` hands out:
  - `title_follows_a_rename`: show `api`, then the same id named `web`. The second frame yields `web | Jetty`.
  - `title_follows_a_switch`: a different workspace id and name yields the new name.
  - `title_returns_to_jetty_without_a_workspace`: workspace cleared yields `Jetty`.
- [ ] **Step 2: Run them.** They are expected to pass at once. If one fails, that is a bug: file it, fix it, and show
  the test failing before the fix.
- [ ] **Step 3: Commit** `test(jetty-ui): the window title follows renames and switches`.

### Task 3: Readable workspace names

**Files:**
- Create: `crates/jetty-core/src/lifecycle/names.rs` (word lists, generator, tests)
- Modify: `crates/jetty-core/src/lifecycle.rs` (`free_workspace_name` → generator; `Model` gains name state),
  `crates/jetty-server/src/router.rs` (seed)
- Modify: tests that assert `workspace-N` names. Find them with
  `grep -rn '"workspace-' crates apps docs/user`, and update the docs that mention the old style.

**Interfaces:**
- Produces:
  - `pub(crate) struct NameGen { state: u64 }`
  - `NameGen::new(seed: u64) -> NameGen`
  - `NameGen::next_free(&mut self, taken: impl Fn(&str) -> bool, cap: usize) -> String`
  - `Model::with_name_seed(self, seed: u64) -> Model` (builder; `Model::new` keeps seed 0, so existing tests stay
    deterministic)

- [ ] **Step 1: Write failing tests in `names.rs`:**
  - `names_are_two_lowercase_words_joined_by_a_dash`: 200 draws from seed 1. Each matches `^[a-z]+-[a-z]+$` and is
    at most 24 bytes.
  - `same_seed_same_sequence` and `different_seeds_differ` (the first 5 names).
  - `names_avoid_taken_names`: `taken` rejects the first pick, so the result differs from it and is not taken.
  - `names_stay_unique_when_the_lists_are_exhausted`: `taken` rejects every bare adjective-noun pair. The result is
    `<adj>-<noun>-<n>`, it is not taken, and its length is at most `cap`.
  - `no_word_is_a_domain_word`: none of `tab`, `window`, `terminal`, `session`, `workspace`, `pane` is in either
    list.
- [ ] **Step 2: Run** `cargo test -p jetty-core names`. Expected: FAIL to compile (`NameGen` not defined).
- [ ] **Step 3: Implement `NameGen`.**
  - About 64 short, common, neutral adjectives and 64 nouns (animals, plants, landforms), as `const &[&str]`.
  - A splitmix64 step for the state.
  - Try at most 64 draws. Then walk the pairs in order. Then add a numeric suffix to the first pair until it is free.
  - Trim to `cap` on a character boundary, as `repo_workspace_name` does.
- [ ] **Step 4: Wire it into `Model`.** Add a `names: NameGen` field. `create_workspace` calls
  `self.names.next_free(|n| self.workspaces.values().any(|w| w.name == n), MAX_WORKSPACE_NAME)`. Borrow the names
  first, as the borrow checker requires.
  - Replace `workspace_name_uses_lowest_free_number` with `new_workspaces_get_generated_unique_names`: three
    windows attach, three distinct names, each matching the pattern.
  - Update the doc comments that say `workspace-N`.
- [ ] **Step 5: Seed it in the router.** `Model::new(recent).with_name_seed(seed)`, where `seed` is the start time's
  nanoseconds since the epoch, XORed with the process id. Workspaces restored from disk keep their names: test
  `restored_workspaces_keep_their_names` with the existing persistence test setup in
  `crates/jetty-server/tests/session.rs`.
- [ ] **Step 6: Gate.** Run `scripts/check.sh` and record the counts.
- [ ] **Step 7: Commit** `feat(jetty-core): new workspaces get readable two-word names`.

### Task 4: Tab contrast

**Files:**
- Modify: `crates/jetty-ui/src/chrome.rs` (`ChromeColors` fields, `chrome_colors`, tests),
  `crates/jetty-ui/src/tabs.rs` (`paint_tab_face`)

**Interfaces:**
- Produces new `ChromeColors` fields, used again in Task 5:

  | Field | Mix from background toward foreground | Crisp dark |
  |---|---|---|
  | `tab` | 0.08 | `#2a2b2e` |
  | `tab_hover` | 0.12 | `#323335` |
  | `tab_active` | 0.22 | `#454648` |
  | `card` | 0.10 | `#2e2f32` |
  | `card_header` | 0.16 | `#3a3a3d` |

  - All five go through `lift_fills` with the others.
  - Also `tab_text`: foreground mixed 0.10 toward background (`#c7c7c7` in Crisp dark), guarded by `ensure_contrast`
    against `tab` and `tab_hover`.
  - `strong` and `text` are also guarded against `tab_active`, `card` and `card_header`.

- [ ] **Step 1: Write failing tests in `chrome.rs`:**
  - `crisp_dark_tab_and_card_fills`: assert the five hex values above for `ColorScheme::default()`.
  - `tab_and_card_text_is_readable_on_every_scheme`: for every name in `jetty_config::SCHEME_NAMES`, `contrast` of
    `tab_text` on `tab` and `tab_hover`, and of `strong` and `text` on `tab_active`, `card` and `card_header`, is at
    least `MIN_CONTRAST`.
  - `fills_step_away_from_the_bar_in_order`: on each scheme, the contrast against `bg` increases in the order `tab`,
    `tab_hover`, `tab_active`.
- [ ] **Step 2: Run** `cargo test -p jetty-ui chrome`. Expected: FAIL (no such fields).
- [ ] **Step 3: Add the fields and paint the tabs.**
  - An unselected tab at rest fills `tab`, and its title and branch use `tab_text`.
  - Hovered: `tab_hover`, with `tab_text`.
  - Selected: `tab_active`, with `strong` for the title (Inter Medium as today) and `text` for the branch.
  - Layout, sizes and gaps unchanged.
- [ ] **Step 4: Screenshot.** Take one of the sandboxed default scheme with four tabs, one active and one hovered if
  you can, and keep it for the owner (Task 11).
- [ ] **Step 5: Gate and commit** `feat(jetty-ui): higher-contrast tabs: every tab a pill, a brighter active one`.

### Task 5: Overview workspace cards

**Files:**
- Modify: `crates/jetty-ui/src/overview/model.rs`:
  - `Row::Workspace` gains `repo_line: String`;
  - the single-worktree group is dropped;
  - terminals listed under a dropped group get `grouped: false`.
- Modify: `crates/jetty-ui/src/overview/list.rs`:
  - `RowText` gains `card: CardPart`;
  - `row_height` returns `ROW2_H` for a workspace header in two-line mode;
  - `paint_row` paints the card and the two-line header.
- Test: `crates/jetty-ui/src/overview/tests.rs` and its snapshots

**Interfaces:**
- Consumes: `ChromeColors::{card, card_header}` (Task 4).
- Produces:
  - `pub(super) enum CardPart { None, Header, HeaderOnly, Body, Last }` (`HeaderOnly`: a collapsed or empty
    workspace);
  - `fn repo_line(ws_name: &str, contexts: &[&GitContextView]) -> String` in `model.rs`. Use the context type that
    `TerminalView.context` carries.

`repo_line` rules (spec §3):

| Workspace's terminals | `repo_line` |
|---|---|
| no context | `""` |
| one repo, one worktree, repo name ≠ workspace name | `repo · branch` |
| one repo, one worktree, repo name = workspace name | `· branch` |
| one repo, several worktrees | the repo name (or `""` when it equals the workspace name) |
| several repos | repo names, in order of first appearance, joined by `, ` |

The branch is the one most terminals in that worktree report. Unknown branch: leave the branch part out.

- [ ] **Step 1: Write failing tests:**
  - `repo_line` table tests, one per row above. Build the contexts as `snapshot_grouped_by_worktree` builds them.
  - `single_worktree_workspace_has_no_group_row`: a workspace whose terminals share one worktree yields
    `Row::Workspace` followed directly by its terminals, at depth 1.
  - `card_parts_cover_each_workspace`: in a workspace view with an expanded workspace (three rows), a collapsed one,
    and Recently Closed, the parts are `Header, Body, Last` for the first, `HeaderOnly` for the second, and `None`
    for the Recently Closed rows.
  - `workspace_header_is_two_lines_when_narrow`: `row_tops` with `two_line = true` gives the header `ROW2_H`.
  - Update `snapshot_grouped_by_worktree` and `snapshot_two_windows_and_a_detached` so the renderer prints
    `repo_line`. Review each snapshot diff by eye: the only changes should be the repo line and the dropped
    single-worktree group.
- [ ] **Step 2: Run** `cargo test -p jetty-ui overview`. Expected: FAIL.
- [ ] **Step 3: Implement the model changes** (`repo_line`, dropped group).
- [ ] **Step 4: Implement the painting.**
  - **Card shape.** Fill each row of a card with `card`, rounded on top for `Header` and on the bottom for `Last`,
    all round for `HeaderOnly`. Inset the body rows by 4 px on the card's sides.
  - **Header.** The header band fills `card_header` across the card's top. A header row is drawn: chevron, name
    (`strong`), `repo_line` (`dim` is not guarded on `card_header`, so use `text`), and the place, right-aligned, in
    `text`.
  - **Two-line header.** Line 1 has the chevron and the name. Line 2 is indented to the name and reads
    `repo_line · place`, elided with `…`.
  - **Selected row.** Fill `card_header` when the list has focus, and `card_header` at half opacity otherwise.
    Hovered: `tab_hover`.
  - **Gaps and cost.** Leave an 8 px gap before each `Header`/`HeaderOnly` row except the first; this goes into
    `row_height`, so `row_tops` stays the one source of geometry. No allocation per frame: compute `CardPart` when
    the texts are built, not while painting.
- [ ] **Step 5: Screenshot.** Take one wide and one narrow screenshot of the sandboxed Overview, grouped by
  workspace, with a two-worktree workspace, a one-worktree workspace named after its repo, a detached workspace and a
  collapsed one. Keep them for the owner.
- [ ] **Step 6: Gate and commit** `feat(jetty-ui): the Overview shows each workspace as a card`.

### Task 6: Protocol 17 and the server side of preview resizes

**Files:**
- Modify:
  - `crates/jetty-protocol/src/messages.rs`: append `ClientMsg::ReleasePreviewSize { term: TerminalId }` and
    `ServerMsg::SizeReleased { term: TerminalId }`;
  - `crates/jetty-protocol/src/lib.rs`: `PROTO_VERSION = 17`;
  - the golden test file: add the new variants as the file's rules require.
- Modify: `crates/jetty-server/src/router/commands.rs`:
  - `Resize` is accepted under `Reach::Shown` when the terminal is this window's preview, and recorded as a hold;
  - `ReleasePreviewSize` ends a hold;
  - `observer_command` gets the same handling for Overview-only windows.
- Modify:
  - `crates/jetty-server/src/router/observers.rs`: `set_preview` ends the window's hold when its preview moves away;
  - `crates/jetty-server/src/router.rs`: a `preview_holds: HashMap<TerminalId, WindowId>` field; `remove_client`
    ends its holds; a terminal's exit drops its entry.
- Modify: `docs/adr/0021-overview-tray-and-notifications.md`, which says a preview may "never resize" and observers
  "never resize a PTY". Amend it: a preview may resize its terminal while it holds the keyboard, and the owning
  window restores the size on `SizeReleased`. Say why in one line.
- Test: `crates/jetty-server/tests/overview.rs`

**Interfaces:**
- Produces, for Task 7:
  - `ClientMsg::ReleasePreviewSize { term }`: sent by the previewing window when its preview lets go;
  - `ServerMsg::SizeReleased { term }`: sent to the window that owns `term` when another window's hold on it ends.

Rules:
- Only a resize of a terminal **outside** the sending window's workspace, accepted because it is that window's
  preview, makes a hold. A window resizing its own terminal goes through `Reach::Workspace` as today and holds
  nothing.
- A hold is the latest window whose preview resize was applied.
- A hold ends on: `ReleasePreviewSize` from the holder, the holder's preview moving away, or the holder
  disconnecting.
- When a hold ends, `SizeReleased` goes to the window whose workspace holds the terminal **at that moment**, if
  there is one and it is not the holder.
- A resize from the owning window is applied as today and does not end the hold.
- The server stores no sizes.

- [ ] **Step 1: Replace `preview_never_resizes` with failing tests** (same `attach`/`preview`/`sync` helpers):
  - `a_preview_resize_reaches_the_terminal`: `a` previews `b`'s terminal and sends `Resize { 100, 40 }`. Both
    clients see 100×40.
  - `releasing_tells_the_owner`: after the above, `a` sends `ReleasePreviewSize`. `b` receives `SizeReleased { tb }`.
    `a` receives none.
  - `moving_the_preview_releases`: `a` previews another terminal instead. `b` receives `SizeReleased`.
  - `disconnecting_releases`: `a` drops. `b` receives `SizeReleased`.
  - `a_release_from_a_former_holder_is_ignored`: `a` and `c` both preview `tb`. `a` resizes, then `c` resizes, then
    `a` releases. `b` receives nothing. Then `c` releases, and `b` receives one `SizeReleased`.
  - `hold_follows_the_owner_at_release`: while `a` holds, `b`'s tab with `tb` moves to a new window `d` (Move Tab to
    New Window). `a` releases. `d` receives `SizeReleased`, and `b` receives none.
  - `exited_terminal_clears_its_hold`: while `a` holds, `tb`'s shell exits (`exit`). `a` releases. Nothing is sent,
    and the server keeps running.
  - `a_detached_terminal_resizes_and_releases_quietly`: `a` previews a terminal of a detached workspace, resizes,
    and releases. The resize is applied, and no `SizeReleased` is sent to anyone.
  - `a_resize_of_a_terminal_not_previewed_is_still_dropped`: `a` resizes `tb` without previewing it. The size is
    unchanged. This is the rest of the old test's guard: scrolling is still dropped too.
- [ ] **Step 2: Run** `cargo test -p jetty-server --test overview`. Expected: FAIL (the variants don't exist).
- [ ] **Step 3: Append the variants and bump to 17.** Update the golden test.
- [ ] **Step 4: Implement the router rules above.** Keep the hold logic in one place: new functions in
  `router/observers.rs` (`hold_preview_size`, `end_preview_hold`), called from the three end points.
- [ ] **Step 5: Amend ADR-0021** as described under Files.
- [ ] **Step 6: Gate and commit** `feat(jetty-server,jetty-protocol): a preview may resize its terminal; the owner is told on release (protocol 17)`.

### Task 7: The client side of preview resizes

**Files:**
- Modify:
  - `crates/jetty-ui/src/app/overview.rs`: start and end of a hold; the preview's fit;
  - `crates/jetty-ui/src/app/view.rs`: `pane_widgets` skips a held terminal;
  - `crates/jetty-ui/src/term_view.rs`: `Resizes::forget(term)`.
- Modify: where `ServerMsg` is dispatched in the client, so `SizeReleased { term }` calls `Resizes::forget(term)`.
- Test: `crates/jetty-ui/src/app/` tests with `ClientApp::for_test()` and `take_sent()`

**Interfaces:**
- Consumes: Task 6's messages.
- Produces:
  - `Resizes::forget(&mut self, term: TerminalId)`;
  - `ClientApp.preview_hold: Option<(TerminalId, (u16, u16))>`: the terminal and the size last sent for it.

Rules (spec §5):
- **A hold starts** when the Overview's focus becomes `Focus::Preview` with a preview selected. The window sends
  `Resize { term, cols, rows }` at the preview's fit (the `fit` that `prepare_overview` computes), and sends it again
  when the fit changes.
- **While held**, `pane_widgets` doesn't send resizes for that terminal. Otherwise the pane pass and the preview
  would fight over its size every frame.
- **A hold ends** when the focus leaves the preview, the preview changes, the Overview closes, or the window
  disconnects.
  - The window does `Resizes::forget(term)`.
  - If the terminal is not in this window's workspace, it also sends `ReleasePreviewSize { term }`.
  - When the terminal is in this window, the pane pass then sends the real size on the next frame.

- [ ] **Step 1: Write failing tests.** State: `for_test()` showing a workspace with terminals 1 and 2, the Overview
  open with terminal 1 previewed. Find the existing Overview-open setup in `app/` tests (`grep -rn "overview" crates/jetty-ui/src/app/*tests*`) and reuse it.
  - `focusing_the_preview_resizes_to_its_fit`: set `Focus::Preview` and run a frame. `take_sent()` holds one
    `Resize` for terminal 1, at the preview's fit, which is smaller than the pane.
  - `the_pane_pass_leaves_a_held_terminal_alone`: two more frames. No `Resize` for terminal 1 is sent.
  - `leaving_the_preview_restores_the_pane_size`: set `Focus::List` and run a frame. One `Resize` for terminal 1 at
    the pane's size, and no `ReleasePreviewSize` (the terminal is this window's).
  - `closing_the_overview_restores_the_pane_size`: the same, closing the Overview instead.
  - `releasing_another_windows_terminal_sends_release`: preview terminal 9 (not in the workspace), focus the
    preview, then leave it. The sent messages are `Resize` (terminal 9), then `ReleasePreviewSize { 9 }`.
  - `size_released_resends_the_pane_size`: feed `ServerMsg::SizeReleased { 1 }` with no hold. The next frame sends
    terminal 1's pane size once.
  - `reconnect_forgets_the_hold`: hold terminal 1, simulate a reconnect (the existing reset path that calls
    `resizes.clear()`). `preview_hold` is `None`, and the pane pass sends normally.
- [ ] **Step 2: Run** `cargo test -p jetty-ui app::`. Expected: FAIL.
- [ ] **Step 3: Implement the rules above.** Update the module doc of `overview/preview.rs`, which says the Overview
  never resizes a terminal.
- [ ] **Step 4: Check it by hand, sandboxed.** In a window with a long prompt line, open the Overview, preview the
  same window's terminal and type a long line. It wraps inside the preview. Close the Overview: the pane is back at
  full width. Repeat with a terminal from a second window, which shrinks while you type and returns afterwards.
  Record the result, or NOT MEASURED.
- [ ] **Step 5: Gate and commit** `feat(jetty-ui): typing in the Overview's preview resizes its terminal to fit`.

*As built:* `Resizes` is the existing `ResizeTracker`. The hold lives in its own module, `app/preview_hold.rs`
(`app/overview.rs` keeps the fit, `preview_fit`), so `app/overview.rs` stays under 400 lines; the tests are in
`app/preview_hold_tests.rs`. The window's closing (`on_exit`) also ends the hold. In
`the_pane_pass_leaves_a_held_terminal_alone` the panes change size under the hold: without that, the test would pass
with no skip at all. One more test, `an_overview_window_holds_and_releases_on_close`, covers `jetty --overview`.

### Task 8: Single window mode: setting, wire value, server deliveries

**Files:**
- Modify:
  - `crates/jetty-config/src/settings.rs`: `WindowMode::Single` (`"single"`) with `as_str`;
  - `crates/jetty-protocol/src/messages.rs`: append `WindowModeView::Single`, still protocol 17;
  - `crates/jetty-ui/src/workspaces.rs`: the prefs mapping (`Single` → `WindowModeView::Single`).
- Modify: `crates/jetty-server/src/router/workspaces.rs` (`deliver`), `router/observers.rs` (`delivery_mode`), and
  the server's `MoveTabToNewWindow` path:
  - **`deliver`:** `Single` behaves as `Switcher` with `follow = true`.
  - **`MoveTabToNewWindow` from a `Single` window:** the tab goes to a new detached workspace, and no `OpenWindow` is
    sent.
  - **Reveal:** a Reveal of a terminal in a detached workspace, from a `Single` window, switches that window to the
    workspace and then reveals the terminal.
- Modify: the tray's open paths on the server. When any connected window's prefs say `Single`, a tray request that
  would send `OpenWindow` goes instead to `last_focused_window()`: switch it to the workspace, then `Raise`. With no
  window connected, the tray still opens one.
- Modify: every `match` on `WindowMode` and `WindowModeView` (Task 0's list). A `_` arm that would treat `Single` as
  `Window` must become explicit.
- Test: `crates/jetty-config` settings tests; `crates/jetty-server/tests/workspaces.rs` and `windows.rs`

- [ ] **Step 1: Write failing tests:**
  - Config: `window_mode_single_parses`: `[workspaces]\nwindow_mode = "single"\n` gives `WindowMode::Single`, and
    `as_str()` gives `"single"`.
  - Server: build each with the setup the existing switcher-mode tests in `crates/jetty-server/tests/workspaces.rs`
    use, sending `SetPrefs` with `window_mode: Single`.
    - `single_mode_new_workspace_switches_this_window`
    - `single_mode_move_tab_to_new_window_detaches_without_opening`: no `OpenWindow` is sent, the tab is in a new
      detached workspace, and the window still shows its workspace.
    - `single_mode_reveal_of_a_detached_terminal_switches_here`
    - `single_mode_tray_open_goes_to_the_last_focused_window`: two windows, one focused last. The tray asks to open
      a detached workspace. The last-focused window gets switched and a `Raise`, and nothing receives `OpenWindow`.
    - `single_mode_tray_open_without_a_window_opens_one`
- [ ] **Step 2: Run them.** Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Gate and commit** `feat(jetty-server,jetty-config): single window mode: deliveries never open a second window`.

### Task 9: Single window mode: the client

**Files:**
- Modify: `crates/jetty-ui/src/app/windows.rs`. In `Single` mode, the launch queue converts each `WindowTarget`
  instead of opening a window:
  - `Workspace(id)` → `SwitchWorkspace { to: AttachTo::Workspace(id) }`;
  - `NewWorkspace { cwd_from, profile }` → the switcher-mode New Workspace message;
  - `Overview { request }` → open the overlay here.

  This is the one choke point that covers New Window, New Workspace, Open in New Window, server `OpenWindow` and
  `new_terminal = "window"`.
- Modify: `crates/jetty-ui/src/workspaces.rs` (`open_workspace`, New Workspace): `Single` behaves as `Switcher`.
- Modify: hide New Window, Open in New Window and Move Tab to New Window in `Single` mode:
  - `crates/jetty-ui/src/menu_tree.rs` and `menus.rs`: the menus, and the tab and pane menus;
  - `crates/jetty-ui/src/palette.rs`;
  - `crates/jetty-ui/src/overview/actions.rs` (`RowAction::OpenInNewWindow`).

  Their shortcuts: New Window acts as New Workspace, and the other two do nothing. Record this in the ledger.
- Modify: the client's launch-time handoff:
  - `crates/jetty-protocol/src/messages.rs`: append `AttachTo::Handoff(HandoffRequest)` and
    `ServerMsg::HandedOff`, still protocol 17. `HandoffRequest` is a new enum `{ Raise, NewWorkspace { cwd_from:
    Option<TerminalId> }, Workspace(WorkspaceId) }` with an `activation_token: Option<String>` beside it in the
    variant.
  - `apps/client/src/main.rs`: in `Single` mode, every launch except `--overview` attaches with `Handoff`. On
    `HandedOff` the process exits 0 without showing a window. Any other reply continues as a normal attach of the
    mapped target.
  - The server's attach path: with a window connected, carry out the request in `last_focused_window()` (switch,
    then `Raise` with the token) and reply `HandedOff`. With none, attach this connection as `Default`,
    `NewWorkspace` or `Workspace`, as today.
  - The activation token comes from `XDG_ACTIVATION_TOKEN` when the desktop set it. Read it in `apps/client` only.
- Test: `crates/jetty-ui` unit tests for the queue conversion and the menu filters;
  `crates/jetty-server/tests/windows.rs` for the handoff

- [ ] **Step 1: Write failing tests:**
  - `single_mode_launch_queue_switches_instead_of_opening`: `for_test()` in `Single` mode, after `new_window(None,
    None)` and `queue_window(ws 7)`. No `WindowLaunch` comes out (`next_launch_for_test` is `None`), and
    `take_sent()` holds the New Workspace message and `SwitchWorkspace { Workspace(7) }`.
  - `single_mode_hides_new_window_entries`: the built menu tree, palette entries and a terminal row's Overview
    actions contain no `NewWindow`, `OpenInNewWindow` or `MoveTabToNewWindow`. In `Window` mode they do.
  - Server, using `TestServer` attach helpers:
    - `handoff_raises_the_last_focused_window`: one window focused, a `Handoff(Raise)` attach. Reply `HandedOff`,
      and the window gets `Raise`.
    - `handoff_new_workspace_switches_it`
    - `handoff_attaches_an_overview_only_window`: the only window is Overview-only, and the request is
      `Workspace(id)`. That window is attached to `id`, and the reply is `HandedOff`.
    - `handoff_without_a_window_attaches_normally`: no windows. The connection becomes a normal window on the
      requested target.
- [ ] **Step 2: Run them.** Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Check by hand, sandboxed, with `window_mode = "single"`.** Run New Window, New Workspace, double-click
  a detached workspace in the Overview, drag a tab out of the window, run `jetty` again from a shell, and run
  `jetty --new-workspace`. Expected: one window throughout. Record the result, or NOT MEASURED.
- [ ] **Step 5: Gate and commit** `feat(jetty-ui,apps/client): single window mode in the client and at launch`.

### Task 10: Fix what Task 1 found

**Files:** decided by Task 1's issues.

- [ ] **Step 1: Re-run Task 1's failing cases on the current branch.** Tasks 7–9 touch the same paths, so some may
  be fixed already. Close those with a comment naming the commit.
- [ ] **Step 2: For each one still failing,** write a test at the lowest layer that shows it:
  - `overview/actions.rs` `outcome` tests for a wrong outcome;
  - `list.rs` click tests for a wrong click mapping;
  - server tests for a wrong Reveal.

  Show it failing, fix it, show it passing. Commit each fix with `Fixes #<n>`.
- [ ] **Step 3: Gate.**

### Task 11: Docs and handover

**Files:**
- Modify:
  - `docs/user/settings.md`: `window_mode = "single"`;
  - the workspace naming in user docs, if mentioned;
  - `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` §7.7 and §7.9: dated notes for single window mode
    and readable names, in the style of the existing notes;
  - ADR-0028: a note that new workspaces get generated names.

- [ ] **Step 1: Write the doc changes.**
- [ ] **Step 2: File issues** for anything deferred, linking this plan.
- [ ] **Step 3: Final gate.** Run `scripts/check.sh` and record the counts.
- [ ] **Step 4: Report to the owner:** the screenshots from Tasks 4 and 5, the ledger of rulings, Task 1's table with
  issue numbers, and the hand checks' results or NOT MEASURED. Don't land.
