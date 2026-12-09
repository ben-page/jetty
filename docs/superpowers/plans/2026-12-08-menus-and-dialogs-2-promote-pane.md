# Menus and dialogs 2: Promote Pane to Tab — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A pane can leave its split and become a new tab directly after its old one, still running, from the Pane menu, its right-click menu, the palette or a bound key.

**Architecture:** The server owns the layout, so the move is a new `ClientMsg::PromotePane { term }` handled by a pure `Model::promote_pane` in `jetty-core` (the same shape as `promote_scratch` and `move_terminal_to_workspace`). The client adds `Command::PromotePane` and `Action::PromotePane` and puts the entry in plan 1's Pane menu and the pane's right-click menu.

**Tech Stack:** Rust; `jetty-core`, `jetty-protocol`, `jetty-server`, `jetty-config`, `jetty-ui` (egui 0.38).

**Spec:** `docs/superpowers/specs/2026-12-08-menus-and-dialogs-design.md` (piece 2). Start from `main` **after plan 1 (`2026-12-08-menus-and-dialogs-1.md`) has landed**: Task 3 edits its `pane_entries`.

## Global Constraints

- Nothing is spawned, killed or recorded: the terminal, its process, scrollback and session continue. The model returns `WorkspaceChanged` only.
- The new tab goes **directly after the tab the pane left**, and is active and focused on the pane.
- No-op (no change, no effects) for an unknown terminal, a terminal outside the client's workspace, the scratch terminal, or a terminal alone in its tab.
- The wire change is appended (ADR-0012): a new last `ClientMsg` variant, a `PROTO_VERSION` bump with its line in the `lib.rs` list, a golden-bytes case.
- `Action::PromotePane` is `"promote_pane"`, unbound by default. Palette and menu label: `Promote Pane to Tab`.
- `jetty-core` stays pure. Standards, TDD, `scripts/check.sh` before every commit. Conventional Commits scoped by crate.

## Review Focus

1. **A client names a terminal in another workspace** (`PromotePane` with a terminal id that window doesn't show): nothing changes in either workspace. Test in Task 2 (`promote_pane_ignores_another_workspaces_terminal`).
2. **The pane keeps running:** after the promotion, typing into it echoes on its screen, and no session for it appears in Recently Closed. Test in Task 2 (`promote_pane_keeps_the_terminal_running`).
3. **The old tab is in the middle** (three tabs, the middle one split): the new tab is index 2, the old third tab moves to 3. Test in Task 1 (`promote_pane_inserts_after_its_old_tab`).
4. **The old tab's focus was the promoted pane:** it moves to a terminal still in that tab, never to the promoted one. Test in Task 1 (`promote_pane_moves_the_old_tabs_focus`).
5. **The key fires with the scratch terminal focused, or with a lone pane:** nothing is sent. Test in Task 3 (`promote_pane_sends_nothing_for_scratch_or_a_lone_pane`).

---

### Task 1: `Model::promote_pane` in `jetty-core`

**Files:**
- Modify: `crates/jetty-core/src/lifecycle/workspaces.rs` (beside `move_terminal_to_workspace`), or a new `lifecycle/promote.rs` if `workspaces.rs` is near the standards' size limit (check its length first)

**Interfaces:**
- Produces: `pub fn promote_pane(&mut self, ws: WorkspaceId, t: TerminalId) -> Vec<Effect>` on `Model`. Empty `Vec` for every no-op in the Global Constraints. Otherwise `vec![Effect::WorkspaceChanged(ws)]`.
- Uses: `remove_from_layout` (`lifecycle.rs`), which already moves the old tab's focus the way closing a pane does; `self.ids.next()` for the new `TabId`; `Layout::leaf(t)`.

- [ ] **Step 1: Write the failing tests** in the module's `mod tests` (state: `lifecycle::test_support` builds models; `one_window()` in `lifecycle/scratch.rs` tests and the `move_terminal_to_workspace` tests in `workspaces.rs` already build split tabs):
  - `promote_pane_makes_a_new_active_tab`: one tab split `a | b`; `promote_pane(ws, b)` returns `[WorkspaceChanged(ws)]`; two tabs; tab 1's layout is `leaf(b)`, focused `b`, `custom_title: None`; `active_tab == 1`; tab 0's layout is `leaf(a)`.
  - `promote_pane_inserts_after_its_old_tab` (Review Focus 3): tabs `[x, a|b, y]`, `promote_pane(ws, b)`: tab order is `[x, a, b, y]` by their terminals; `active_tab == 2`.
  - `promote_pane_moves_the_old_tabs_focus` (Review Focus 4): tab `a|b|c` focused on `b`; after `promote_pane(ws, b)` the old tab's `focused` is `a` or `c` and is in its layout.
  - `promote_pane_is_a_no_op_for_a_lone_pane_scratch_or_unknown`: each of a terminal alone in its tab, the workspace's scratch terminal, and `TerminalId::from(999)`: returns no effects and the workspace is unchanged (`==` before and after).
  - `promote_pane_ignores_a_terminal_of_another_workspace`: two workspaces, `ws1` with `a|b`; `promote_pane(ws2, b)` returns no effects; `ws1` unchanged.
  - `promote_pane_spawns_and_kills_nothing`: the returned effects contain no `SpawnTerminal`, no kill and no session-record effect (assert the exact vector).
- [ ] **Step 2: Run** `cargo test -p jetty-core promote_pane`. Expected: FAIL (no method).
- [ ] **Step 3: Implement** `promote_pane`: find the tab of `ws` whose layout holds `t` (the scratch terminal is in no tab's layout, so it is excluded by construction); return empty if none or the tab has one terminal; `remove_from_layout(ws, t)`; insert the new tab at the old tab's index + 1; set `active_tab` to it.
- [ ] **Step 4: Run** `cargo test -p jetty-core`. Expected: all pass; report the counts.
- [ ] **Step 5: Commit:** `scripts/check.sh`; stage the file(s) by path; `git commit -m "feat(jetty-core): promote a pane to a tab after its own"`.

### Task 2: The wire message and the server

**Files:**
- Modify: `crates/jetty-protocol/src/messages.rs` (append the variant), `crates/jetty-protocol/src/lib.rs` (`PROTO_VERSION` and its list), `crates/jetty-protocol/src/caps.rs` (the valid-messages test list), `crates/jetty-protocol/tests/golden.rs`
- Modify: `crates/jetty-server/src/router/commands.rs` (route it next to `PromoteScratch`)
- Test: `crates/jetty-server/tests/scratch.rs` or a new `crates/jetty-server/tests/promote_pane.rs` (same `TestServer` / `attach` helpers)

**Interfaces:**
- Consumes: `Model::promote_pane` (Task 1).
- Produces: `ClientMsg::PromotePane { term: TerminalId }` (field named `term` like `MoveTerminalToWorkspace`), documented "Turn a pane of this window's workspace into a new tab after its own." Appended as the last variant.

Before Step 1: read `main`'s `PROTO_VERSION` and the last `ClientMsg` variant index. Another plan may have bumped them since this plan was written; take the next free version and index. The golden case's bytes follow the existing `MoveTerminalToWorkspace` case in `golden.rs`.

- [ ] **Step 1: Write the failing tests:**
  - In `golden.rs`: `assert_bytes(&ClientMsg::PromotePane { term: TerminalId(3) }, "<variant index, then the u64>")`, with the index from the check above, written out the way the neighbouring cases are.
  - In `caps.rs`'s valid-messages list: add `ClientMsg::PromotePane { term: crate::TerminalId(3) }`.
  - Server, `promote_pane_makes_a_tab_and_keeps_it_running` (Review Focus 2) (state: `TestServer::start()`, `attach`; split the first terminal with `ClientMsg::Split` as the existing split tests do): send `PromotePane { term: b }`; `wait_workspace(|w| w.tabs.len() == 2)`; the active tab's terminals are `[b]`; then `type_str(b, "echo still-here\n")` and `wait_screen(b, "still-here")`; the closed-sessions list does not contain `b`.
  - Server, `promote_pane_ignores_another_workspaces_terminal` (Review Focus 1): two clients on two workspaces; client 2 sends `PromotePane` for client 1's split pane; client 1's workspace still has one tab with both panes (send a harmless message afterwards and wait for its reply, so the check is not a race).
- [ ] **Step 2: Run** `cargo test -p jetty-protocol golden caps` and `cargo test -p jetty-server promote_pane`. Expected: FAIL (no variant).
- [ ] **Step 3: Implement:** the variant, the version bump with its line ("13: `PromotePane`." or the next free number), and in `commands.rs` `ClientMsg::PromotePane { term } => self.model.promote_pane(ws, term.into())`, scoped to the client's own `ws` like its neighbours. If anything else matches `ClientMsg` exhaustively (for example `overview_actions.rs`), add the arm there with the same meaning as `PromoteScratch`'s.
- [ ] **Step 4: Run** `cargo test -p jetty-protocol -p jetty-server`. Expected: all pass; report the counts.
- [ ] **Step 5: Commit:** `scripts/check.sh`; stage by path; `git commit -m "feat(jetty-protocol): PromotePane message, served by jetty-server"`.

### Task 3: The client: command, action, menus

**Files:**
- Modify: `crates/jetty-config/src/keys.rs` (`actions!`: `PromotePane => "promote_pane", "Turn the focused pane into a new tab (unbound by default).";` after `PromoteScratch`)
- Modify: `crates/jetty-ui/src/palette.rs` (`action_label`: `Action::PromotePane => "Promote Pane to Tab"`)
- Modify: `crates/jetty-ui/src/menus.rs` (`Command::PromotePane(TerminalId)`; `MenuContext.focused_alone_in_tab: bool`; `pane_menu` gains the entry after Split Down)
- Modify: `crates/jetty-ui/src/menus/entries.rs` (`pane_entries`: Promote Pane to Tab first after the separator that follows Resize Panes)
- Modify: `crates/jetty-ui/src/app/menu_mode.rs` (fill `focused_alone_in_tab`), `crates/jetty-ui/src/app/workspaces.rs` (a pure `alone_in_tab(ws: &WorkspaceView, term: TerminalId) -> bool` beside `only_terminal`)
- Modify: `crates/jetty-ui/src/app/keys.rs` (`Action::PromotePane => self.focused.map(Command::PromotePane)`), `crates/jetty-ui/src/app/commands.rs` (send it)
- Docs: `docs/user/keyboard.md` (Pane menu list; the `promote_pane` row in the shortcuts table as unbound)
- Test: `crates/jetty-ui/src/menus/tests.rs` and its snapshot, `crates/jetty-ui/src/app/workspaces.rs` tests, `crates/jetty-ui/src/app/commands.rs` tests, `crates/jetty-config/src/keys.rs` tests

**Interfaces:**
- Consumes: `ClientMsg::PromotePane { term }` (Task 2); `pane_entries` (plan 1).
- Produces: `Command::PromotePane(TerminalId)`; `Action::PromotePane`; `alone_in_tab`.

The entry is disabled when there is no workspace, no focused pane, or the focused pane is alone in its tab. The right-click item in `pane_menu` is disabled under the same rule for its own terminal. Running the command re-checks `alone_in_tab` against the current workspace and sends nothing when it is alone, when the terminal is the scratch terminal, or when there is no workspace.

- [ ] **Step 1: Write the failing tests:**
  - `keys.rs`: `"promote_pane".parse::<Action>() == Ok(Action::PromotePane)`; `default_bindings()` binds no chord to it.
  - `app/workspaces.rs`: `alone_in_tab_is_per_tab`: workspace with tabs `[a, b|c]`: `alone_in_tab(a)` true, `alone_in_tab(b)` false, unknown terminal false.
  - `menus/tests.rs`: `items_sit_in_their_noun_menus` adds `("Pane", Command::PromotePane(t))`; `promote_pane_is_disabled_for_a_lone_pane`: with `focused_alone_in_tab: true` the entry is present and disabled, with `false` enabled; `a_window_with_no_workspace_disables_what_needs_one` covers it. Regenerate the snapshot (`INSTA_UPDATE=always cargo test -p jetty-ui built_in_letters_are_pinned`) and check the Pane menu's letters by eye.
  - `app/commands.rs`: `promote_pane_sends_for_a_split_pane`: `ClientApp::for_test()`, `show(split(SplitDir::Right, term(1), term(2)))`, run `Command::PromotePane(term(2))`: `take_sent() == [ClientMsg::PromotePane { term: term(2) }]`. `promote_pane_sends_nothing_for_scratch_or_a_lone_pane` (Review Focus 5): with `with_scratch(..)` and the scratch id, and with a single-terminal workspace: `take_sent()` is empty.
- [ ] **Step 2: Run** `cargo test -p jetty-config promote_pane` and `cargo test -p jetty-ui promote_pane alone_in_tab menus`. Expected: FAIL.
- [ ] **Step 3: Implement** as above. Every exhaustive `match` on `Action` (palette label, `app/keys.rs`) gets its arm; the compiler lists them.
- [ ] **Step 4: Run** `cargo test --workspace`. Expected: all pass; report the counts.
- [ ] **Step 5: Docs:** `docs/user/keyboard.md`: Promote Pane to Tab in the Pane menu list, and a `promote_pane` row marked unbound in the shortcuts table.
- [ ] **Step 6: Commit:** `scripts/check.sh`; stage by path; `git commit -m "feat(jetty-ui): Promote Pane to Tab in the Pane and right-click menus"`.

### Task 4: Close the plan

- [ ] **Step 1:** Rebase onto `main`; check whether another plan bumped `PROTO_VERSION` or appended a `ClientMsg` since Task 2. If so, renumber this plan's version and variant index, update the golden case, and re-run `cargo test -p jetty-protocol`.
- [ ] **Step 2:** `scripts/check.sh`. Report `cargo test --workspace` counts (Passed: N, Failed: 0).
- [ ] **Step 3:** In a sandboxed client (separate XDG dirs), split a tab, promote the right pane from the Pane menu and from the right-click menu, and confirm the tab appears after the old one with the program still running. If the session can't run a window, write NOT MEASURED and list the steps for the owner.
- [ ] **Step 4:** Report the ledger of rulings and hand the branch to the owner to land with `scripts/land.sh`.
