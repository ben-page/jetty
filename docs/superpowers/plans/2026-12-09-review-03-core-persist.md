# Review Fixes 03: Core and Persist Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fix the status record that outlives its program (it keeps the tab title and silences later bells). State
and check the model's invariants. Make the JSON stores survive a version bump or a downgrade. Clear the small
`jetty-core` and `jetty-persist` findings of the 2026-12-09 review.

**Architecture:**
- **Status.** A record that is still there when the shell returns becomes a result: it gives its status and message
  only. The change is inside `StatusEngine`; its public methods and the server do not change.
- **Stores.** One generic versioned JSON file in `jetty-persist` owns read, version check, migrate, quarantine, temp
  cleanup and save. The three stores keep their DTOs and public types. `write_atomic` stays as it is.
- **Ports.** `StoreError` gains structure and a "newer version" case; the store traits gain `Send` and a written
  contract. In `crates/jetty-core/src/ports.rs` this plan edits only `StoreError` and the three store traits (plan 04
  edits `ContextProvider` in the same file).
- **Conformance.** Suites for the three store ports live in `jetty-core` beside the adapter suite, behind the
  `conformance` feature. The JSON stores and every fake run them.
- **Model.** The invariants go into `Model`'s rustdoc, a test-only check runs after every operation in the lifecycle
  tests, and a fixed-seed test applies random operations. The API holes the issue names are closed.
- **Typed ids.** `Launch.agent` and `TerminalInfo.agent` become `Option<AdapterId>`, converted in `launch_of` at the
  router boundary. The wire does not change.
- **Not done here:** no `Clock` port, no time newtype, no file lock, no wire change.

**Tech Stack:** Rust 1.100, edition 2024; thiserror 2; serde and serde_json 1 (in `jetty-persist` only). No new
dependency.

**Spec:** issues #197, #201, #202, #203 (the "jetty-core" and "jetty-persist" bullets) and #196 (the conformance
bullet, for the three store ports). Read each with `gh issue view <n>`; the issue wins where this plan is silent.
Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`. **Binding:** `docs/engineering/standards.md`,
ADR-0006 (vocabulary), ADR-0029 (mixed builds are a supported state).

## Owner decisions taken by this plan

| Decision | This plan's choice | Cost of choosing otherwise |
|---|---|---|
| The title and app of a finished program whose Done or Error result is not yet seen | Dropped when the shell returns. The badge and message stay until seen. | Keeping them: the tab shows a dead program's title until the user looks at it. |
| A `Clock` port in core (standards §1.1, §3) | None. Core keeps taking `now` as an argument; plan 12 amends the standards. | A port: every `Model` and `StatusEngine` call site changes, for no behaviour. |
| A newtype for unix seconds | Not in this plan: 22 signatures and about 246 call sites at `7bce084`. A follow-up issue is filed. | Doing it here: a mechanical edit of most lifecycle tests, on top of Task 6. |
| A store file from another version | `1..=VERSION` loads through a migrate step. A newer file is left untouched: `load` reports it and `save` refuses. | Quarantining a newer file: a downgrade empties the store (today's behaviour). |
| A store format change with no version bump (`#[serde(default)]` fields) | From now on every format change bumps the file's `VERSION`. | No bump: an older binary saves the file back without the new field. |
| A stored value that parses but core rejects | One policy for all three files: drop the smallest unit that holds it, keep the rest. One bad adapter id no longer quarantines every consent answer. | Quarantining the file: the user is asked for every consent again. |
| Fields nothing reads (`exited`, `kind`, `progress`, `BlockedKind`, the `*_ms` stamps) | Deleted. A 7501 report with `kind=` or `progress=` is still accepted. | Keeping them: the feature that needs one (#63 for progress) finds it there, untested. |
| Two servers sharing one state directory (#203) | Deferred to a new issue: what the second server does needs the owner. | A lifetime lock here: the second server runs without Recently closed. |
| Core modules become private in this plan (Task 9) | Yes, as the last task: 46 `use` lines in other crates, 33 of them in `jetty-agents`. | Moving it to plan 13 with the protocol half: no rebase friction for plan 04. Dropping Task 9 affects no other task. |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh fix-core-persist`. Never commit on `main`. The executing
  session does not land; the owner lands with `scripts/land.sh`.
- TDD. Show every new check failing once before trusting it. A filter that matches nothing exits 0: read the
  "running N tests" line. The gate is `scripts/check.sh`; report counts ("Passed: N, Failed: 0"), never "tests pass".
- Every task leaves a building tree and a passing gate.
- Conventional Commits scoped by crate. Stage by path. A commit for #197, #201 or #202 says `Fixes #<n>`. Commits for
  #203 and #196 say `Refs #<n>`: other plans hold their remaining bullets, so this branch closes neither.
- Keep a ledger of rulings: each deviation from this plan, the reason, and the cost if wrong. Report it at the end.
- `jetty-core` stays pure: no I/O, threads, OS, GUI, serde or clock. Time keeps arriving as an argument.
- `thiserror` in libraries. No `unwrap` or `expect` outside tests, except a documented invariant. serde stays in
  `jetty-persist`. Use the domain vocabulary (window, workspace, tab, terminal, session, context).
- The wire does not change: `PROTO_VERSION`, `SUPPORTED_PROTOS` and the golden bytes stay. If a task seems to need a
  wire change, stop and record a ruling.
- No store file changes format: every `VERSION` stays 1, and files written before this plan load unchanged.
- In crates another plan owns (`jetty-agents`, `jetty-server`, `jetty-term`, `jetty-ui`), change only the lines a
  task names. Do not tidy around them.

## Review Focus

1. **A new program starts before the old result is seen.** `Report(done)`, shell returns, a program takes the
   foreground, bell. Expected: the bell attracts, the old title and app are gone, and `Seen` then removes the result
   although a program owns the foreground. *Pinned in Task 1* (`a_later_program_is_not_silenced_by_an_unseen_result`).
2. **A newer file whose body today's DTO cannot parse.** Expected: reported as newer, bytes unchanged, no
   `.corrupt-` file. *Pinned in Task 3* (`a_newer_file_is_reported_and_left_untouched`).
3. **A newer build writes the file after this process loaded it** (ADR-0029: old and new windows share
   `client-state.json`). Expected: this process's next `save` refuses. *Pinned in Task 3*
   (`save_refuses_a_file_that_became_newer_after_load`).
4. **A damaged `recently-closed.json`: an id of `u64::MAX`, or the same id twice.** Expected: the other records load,
   nothing panics, and no id is issued twice. *Pinned in Task 5*.
5. **A launch names an agent id core rejects.** Expected: the terminal starts with no agent. *Pinned in Task 8*
   (`launch_of_drops_an_agent_id_core_rejects`).

## Out of scope

- `AdapterId::claude_code()` in core, the `ContextProvider` port, and the #203 sentence "`ContextService` does not
  say whether an answer can arrive after `forget`": plan 04 (`fix-agents-context`), which owns the context ports.
- One atomic file replace (#189): plan 14. This plan calls `write_atomic` as it is.
- The "jetty-protocol" bullets of #203, and private modules in `jetty-protocol`: plan 13. Perf bullets: plan 19.
- A lock on store files, and the unix seconds newtype: new issues, filed in the closing task.
- Conformance suites for `PaletteSource`, `ObjectHandler`, `Starter`, the engine's `Sink` and the context and agent
  service traits; the other bullets of #196: plans 01 and 12.
- The redundant `+ Send` on store holders (`jetty-agents`, `jetty-server`, `jetty-ui`): harmless; left to their plans.
- **Notes for plan 12 (`review-docs`); this plan edits no standards text:**
  - §1.1 calls protocol a "leaf crate" (it depends on core). §1.2 says persist stores "layout" (no such store).
  - §1.1 and §3 name a `Clock` port. The rule becomes "core takes `now` as an argument".
  - §1.3: the store ports now have suites; narrow the rule or file the remaining traits.
  - New rule: a store format change bumps the file's version; a store never writes over a newer file.

---

### Task 0: Pre-flight

**Files:** none changed.

- [ ] **Step 1: Check each claim against the tree** and record true or false in the ledger. If a bug is already
  fixed, keep the task's tests and drop its fix. If a task's premise is gone, record a ruling and drop the task.
  - #197: in `crates/jetty-core/src/status.rs`, `shell_in_foreground` drops only Working and Blocked, `Seen` turns
    Done and Error into Idle, and `may_attract` needs `records.is_empty()`.
  - #202: `git grep -n "unknown version" crates/jetty-persist/src` has three hits.
  - #201: `git grep -n "pub fn create_repo_workspace\|pub fn move_tab_to_new_workspace\|_now_unix" crates/jetty-core`;
    `detach_window` ends in `Vec::new()`.
  - #203 ids: `crates/jetty-core/src/ids.rs` has `saturating_add(1)` and `self.next += 1`.
  - #203 dead fields: for each of `exited`, `BlockedKind`, `progress`, `started_ms`, `ended_ms`, `at_ms`, `now_ms`,
    run `git grep -n <name> -- crates apps tools`. Expected readers: only `jetty-core` tests, the `jetty-term`
    parser and its tests, and one `now_ms()` call in `crates/jetty-server/src/router/launch.rs`.
  - #203 ids as strings: `Launch.agent` and `TerminalInfo.agent` are `Option<String>`; `ActivityEntryId(pub u64)`.
  - #203 ports: no store trait has a `Send` bound; `git grep -n "trait Clock"` finds nothing.
  - #203 modules: count `use` paths through a core module outside core (46 at `7bce084`):
    `git grep -n "jetty_core::[a-z_]*::" -- crates apps tools ':!crates/jetty-core'`.
  - #196: `git grep -n "Store for " -- crates apps tools` lists three JSON stores and six fakes (`NullStore`,
    `Store`, `Preloaded`, `GatedStore`, `MemStore`, `NoStore`).
  - `git log --oneline 7bce084..main -- crates/jetty-core crates/jetty-persist`: read anything that landed since.
- [ ] **Step 2: Baseline gate.** Run `scripts/check.sh` and record the counts. A failure that reproduces at
  `git merge-base main HEAD` is pre-existing: file it and go on.

### Task 1: A record that outlives its program

**Issue:** #197.

**Files:** Modify and test `crates/jetty-core/src/status.rs`.

**Requirement:** When the shell takes the foreground back (`ForegroundShell(true)` or a prompt mark), Idle, Working
and Blocked records are removed. Done and Error records stay as results until seen. From then on a result gives its
status and message only: no title, no app, and it does not stop a later bell or notification from attracting. `Seen`
removes a result whichever owns the foreground, and removes Done and Error records whenever the shell owns it. A
report with a result's id makes it an ordinary record again. For a program that still owns the foreground, `Seen`
works as today (Done and Error become Idle and stay, with their title).

**Tests** (in `status.rs`; state from `engine()`, `rep()`, `prompt()`, and `report()` with `title`, `app` or `msg`
set on it, as `app_and_title_come_from_root_or_nearest` does):
- `a_record_that_outlives_its_program_frees_the_title_and_the_bell`: the trace in #197, exactly.
- `a_later_program_is_not_silenced_by_an_unseen_result`: Review Focus 1.
- `an_idle_record_goes_when_the_shell_returns`: no `Seen` is needed for the title to go.
- `a_report_over_a_result_is_a_live_record_again`.
- Adversarial: both routes for the shell's return; a child record (`id = "a/b"`) that carries the app; a
  notification as well as a bell; an Error result's message still shown until seen; `apply` returns true when `Seen`
  removes a result; a status printed at the prompt (reported while the shell owns the foreground, see `sample` in
  `crates/jetty-server/src/router/status.rs`) is kept until the shell's next return.
- These must pass unchanged: `shell_foreground_drops_working_and_blocked_keeps_done`,
  `seen_clears_done_failed_new_output_but_not_blocked`, `notification_and_bell_need_a_program_and_no_7501`.

- [ ] Write the tests. Run `cargo test -p jetty-core status::tests`. Expected: the new tests fail (the bell does not
  attract; `title()` is still `Some`).
- [ ] Implement inside `StatusEngine`. No public signature changes.
- [ ] Run `cargo test -p jetty-core` and `cargo test -p jetty-server`; record the counts.
- [ ] Commit: `fix(jetty-core): a status record that outlives its program frees the title and the bell`, `Fixes #197`.

### Task 2: The store ports say what they promise

**Issue:** #203 (jetty-core, the "Store port contracts" bullet, less its `ContextService` sentence); #202 (the
contract of `load`).

**Files:** Modify `crates/jetty-core/src/ports.rs` (`StoreError` and the three store traits only),
`crates/jetty-persist/src/atomic.rs` (`io_err`, `quarantine`), and the `encode` error sites in `store.rs`,
`client_state.rs` and `consent.rs`.

**Requirement:**
- `StoreError::Io` keeps what was being done, the path and the cause apart. The cause is reachable through
  `Error::source`; the one-line message still names all three. First read standards §1.1 for what core may name from
  `std`. If `std::io::Error` or `PathBuf` is ruled out, carry a boxed error and a `String`, and record the ruling.
- A new `StoreError` case for a file written by a newer version, carrying the version found and the newest one
  supported. Task 3 returns it.
- `SessionStore` and `ConsentStore` require `Send`; `ClientStateStore` requires `Send + Sync`.
- Each trait's rustdoc states: which thread calls it (find the callers; `ConsentStore` is called on the agent host's
  thread, not "off the UI thread"); that calls may block on storage; that `save` replaces the whole content and a
  reader sees the old or the new content, never a mix; that `load` may clean up (remove leftover temp files, move an
  unreadable file aside, after which the next `load` is empty); that a newer file is reported and never changed.

**Tests:** `io_errors_keep_their_cause` in `atomic.rs`'s tests (an `io::Error` built by hand; assert `source()` and
the message). A compile-time check that a boxed store of each trait is `Send`. Adversarial: a path that is not UTF-8.

- [ ] Write the tests. Run `cargo test -p jetty-persist atomic`. Expected: a compile error (no `source`, no bound).
- [ ] Implement. Run `cargo test -p jetty-core -p jetty-persist`, then `cargo check --workspace --all-targets`.
- [ ] Commit: `refactor(jetty-core,jetty-persist): store errors keep their cause; store ports state their contract`,
  `Refs #203`.

### Task 3: One versioned store file

**Issue:** #202; #203 (jetty-persist, first bullet).

**Files:** Create `crates/jetty-persist/src/versioned.rs`. Modify `crates/jetty-persist/src/lib.rs`, `store.rs`,
`client_state.rs`, `consent.rs`, `atomic.rs`.

**Requirement:**
- One type owns the skeleton of all three stores: temp cleanup on `load` (the consent store gains it), read, version
  check, migrate, parse, quarantine, save.
- The version is read before the body is interpreted. `1..=VERSION` loads, through one migrate step per version
  below the current one. Any whole number above `VERSION`, however large, is "newer": `load` returns the newer error
  and the file is neither renamed nor rewritten.
- `save` reads the version on disk first and refuses a newer file with the same error. A missing file, an older or
  equal version, or an unreadable body is written over, as today. An I/O error on that read is returned; nothing is
  written.
- No version, a version that is not a whole number of 1 or more, or a body that does not parse as its own version:
  moved aside as today and reported `Corrupt`.
- One leniency policy, stated in the module's rustdoc with the version-bump rule (see the decisions table). The
  consent store follows it: a bad adapter id drops that answer and keeps the others. Dropped units are logged.

**Tests:**
- In `versioned.rs`, against a test-only format with two versions and a migration (the task adds it; the three real
  files have one version): `an_older_version_is_migrated_and_saved_as_current`,
  `a_newer_file_is_reported_and_left_untouched`, `save_refuses_a_file_that_became_newer_after_load`,
  `a_file_without_a_usable_version_is_moved_aside`.
- Adversarial versions: missing, `0`, `-1`, `"1"`, `1.5`, `null`, a number above `u32::MAX`; a newer file whose
  `items` is not a list.
- Per store, update the version-2 cases: `corrupt_case` and `store_corrupt_file_reports_corrupt_and_is_preserved`
  (`store.rs`), `corrupt_client_state_is_moved_aside` (`client_state.rs`),
  `consent_store_round_trips_and_quarantines_corrupt` (`consent.rs`, also its `Bad Id` case).
- New in `consent.rs`: `one_bad_adapter_id_drops_that_answer_only`, and `consent_load_removes_stale_temp_files`
  (state as `load_removes_stale_temp_files` in `client_state.rs` builds it).
- These must pass unchanged: `store_creates_missing_state_dir`, `store_write_is_atomic`, `store_roundtrip`.

- [ ] Write the `versioned.rs` tests and the per-store changes. Run `cargo test -p jetty-persist`. Expected: the
  version-2 cases fail with `Corrupt` and a `.corrupt-` file.
- [ ] Implement the type, then move each store onto it, one store per commit.
- [ ] Run `cargo test -p jetty-persist`; record the counts.
- [ ] Commits: `fix(jetty-persist): a newer store file is left untouched; older versions migrate` (`Fixes #202`);
  `refactor(jetty-persist): the three stores share one versioned file` (`Refs #203`).

### Task 4: Conformance suites for the store ports

**Issue:** #196 (the conformance bullet, store ports only).

**Files:** Create `crates/jetty-core/src/ports/store_conformance.rs`. Modify `crates/jetty-core/src/ports.rs` (one
`mod` line, gated like `agent::conformance`), `crates/jetty-core/Cargo.toml` (the feature's comment), and the
dev-dependencies of `jetty-persist`, `jetty-server` and `jetty-ui` (as `crates/jetty-agents/Cargo.toml` does). Test:
one call per implementation, beside each: `store.rs`, `consent.rs`, `client_state.rs` (`jetty-persist`); `NullStore`
(`crates/jetty-server/src/router/test_support.rs`), `Store` (`crates/jetty-server/src/persist.rs`), `GatedStore`
(`crates/jetty-server/tests/common/mod.rs`), `Preloaded` (`crates/jetty-server/tests/shell_integration.rs`),
`MemStore` (`crates/jetty-agents/tests/host.rs`), `NoStore` (`crates/jetty-ui/src/app/test_support.rs`).

**Requirement:** One suite per port. It takes a way to make a new store and whether the store keeps what it is given
or discards it (a null object). It checks the contract Task 2 wrote: a new store loads empty (or the default)
without error; two loads agree; after `save`, a keeping store loads exactly what was saved, in order, and a
discarding store loads what it loaded before; a second `save` replaces; saving nothing empties. A fake that cannot
meet a clause is fixed. If its purpose forbids that (`GatedStore` holds `save` until released), run the suite in the
state where the clause holds and record a ruling.

**Tests:** the suite's own tests in `store_conformance.rs` show each clause failing: a store that appends on `save`,
one that reorders, one that fails a first `load`, each expected to panic. Adversarial content: `RECENTLY_CLOSED_CAP`
records; a record with every optional field set and one with none; both consent states for several adapters; a
client state at each end of its range.

**Interfaces:** `session_store_conformance`, `consent_store_conformance`, `client_state_store_conformance`. Task 9
moves their public path.

- [ ] Write the suites and their own tests. Run `cargo test -p jetty-core store_conformance`. Expected: each
  bad-store test fails until its clause is checked.
- [ ] Call the suite for each implementation; fix what it finds. Run `cargo test --workspace`; record the counts.
- [ ] Commit: `test(jetty-core,jetty-persist,jetty-server,jetty-agents,jetty-ui): store ports have conformance suites`,
  `Refs #196`.

### Task 5: Damaged session ids

**Issue:** #203 (jetty-core, first bullet).

**Files:** Modify and test `crates/jetty-core/src/ids.rs`, `session.rs`, `lifecycle.rs` (`Model::new`).

**Requirement:** Seeding the model with loaded records never lets the generator reissue an id or overflow. Core drops
a record whose id is above a bound named in `ids.rs`, or repeats the id of a newer record, so every `SessionStore`
is covered. Duplicates are dropped before the list is cut to its cap. `IdGen` never wraps: below the bound the end is
unreachable, and that is the documented invariant.

**Tests:** `a_loaded_id_at_the_limit_is_dropped_and_ids_stay_unique` and `duplicate_loaded_ids_keep_the_newest`, in
`lifecycle.rs`'s tests (state: the `SessionRecord` literal in `new_ids_start_past_loaded_sessions`; `rec(id)` in
`session.rs`). Adversarial: `u64::MAX`, `u64::MAX - 1`, the bound and the bound plus one; 50 good records behind a
duplicate; after loading, close a terminal and check the new record's id against every loaded id.

- [ ] Write the tests. Run `cargo test -p jetty-core new_ids loaded_id`. Expected: a panic, "attempt to add with
  overflow".
- [ ] Implement. Run `cargo test -p jetty-core`; record the counts.
- [ ] Commit: `fix(jetty-core): damaged session ids are dropped on load; the id generator never wraps`, `Refs #203`.

### Task 6: The model's invariants

**Issue:** #201.

**Files:** Create `crates/jetty-core/src/lifecycle/invariants.rs` (test-only). Modify `crates/jetty-core/src/lifecycle.rs`,
`lifecycle/windows.rs`, `lifecycle/workspaces.rs`. Call sites: `crates/jetty-server/src/router.rs` (`attach`, the
`detach_window` call), `router/observers.rs` (`attach_empty_window`), `router/windows.rs` (`move_tab_to_new_window`),
`router/workspaces.rs` (`place_tab`), and the tests in `view.rs`, `overview_view.rs` and `router/status.rs`.

**Requirement:**
- `Model`'s rustdoc lists the six invariants of #201.
- A test-only `check_invariants` panics naming the broken rule. It runs after every public mutating call in every
  lifecycle test. Wire it in once, inside the model, not test by test.
- A fixed-seed test applies random operations across the whole public mutating API and checks after each. No new
  dependency (`lifecycle/names.rs` and `agent/conformance.rs` show the house generator).
- Every attach call refuses a window that already shows a workspace: no change, and the caller is told.
- No public call leaves a workspace without a tab. `create_repo_workspace` becomes private. `place_tab` uses a model
  call that creates the repo's workspace only together with its first tab, for a new tab and for a reopen.
- One path moves a tab to a new workspace: `move_tab_to(.., WorkspaceDest::New, ..)`. Delete
  `move_tab_to_new_workspace`.
- `detach_window` returns nothing. `attach_window` and `attach_window_with` lose the unused time argument.

**Tests:**
- `check_invariants_catches_each_rule`: break each rule through the fields (state: `two_windows()` in
  `lifecycle::test_support`); each must panic.
- `random_operations_keep_the_invariants`. Adversarial: live and unknown ids; a window attaching twice; a window id
  used again after detach; the last tab moving; a scratch terminal as a move target; two workspaces whose terminals
  share a repo (`ctx(repo)` in `lifecycle/workspaces.rs`'s tests); `quit_all` in the middle.
- `attach_refuses_a_window_that_already_shows_a_workspace` (all four attach calls).
- `a_reopen_into_a_repo_workspace_leaves_no_empty_workspace` (an unknown session; state: `closed()` in
  `lifecycle/overview.rs`'s tests).
- Move `move_tab_to_new_workspace_creates_a_detached_workspace`, `moved_tab_workspace_waits_detached_for_its_window`
  and `move_only_tab_to_new_workspace_is_refused` onto `move_tab_to`.
- A violation the random test finds: fix it when a guard does it. Otherwise leave that operation out of the
  generator, record a ruling with the seed, and list a follow-up issue.

- [ ] Write the check and `check_invariants_catches_each_rule`; see each case fail before its rule is checked. Wire
  the check in. Run `cargo test -p jetty-core lifecycle`. Commit:
  `test(jetty-core): the model states its invariants and checks them in every lifecycle test`.
- [ ] Write the random test and the two refusal tests; see them fail. Close the holes. Run
  `cargo test -p jetty-core -p jetty-server`. Commit: `fix(jetty-core,jetty-server): the model refuses a second
  attach and never leaves an empty workspace`.
- [ ] Collapse the duplicate move and change the two signatures; the compiler lists the call sites. Run
  `cargo test --workspace`; record the counts. Commit: `refactor(jetty-core,jetty-server): one way to move a tab to
  a new workspace; attach and detach drop dead parts`, `Fixes #201`.

### Task 7: Fields nothing reads

**Issue:** #203 (jetty-core, second bullet).

**Files:** Modify `crates/jetty-core/src/model.rs`, `lifecycle.rs`, `lifecycle/overview.rs` (`reveal`), `status.rs`,
`command.rs`, `lifecycle/command.rs` (`shell_mark`), `lib.rs`; `crates/jetty-term/src/program_status.rs`,
`events.rs` and `tests/`; `crates/jetty-server/src/router/launch.rs` (`now_ms`); test literals the compiler names.

**Requirement:** The fields and arguments in the decisions table are gone. Behaviour does not change: a 7501 report
that carries `kind=` or `progress=` gives the same state, id, app, title and message as before, and a bad value in
either still fails the report as any bad value does. If Task 0 found a reader of one, keep that one and record it.

**Tests:** `kind_and_progress_keys_do_not_change_a_report`, in `crates/jetty-term/src/tests/status.rs` (state:
`osc()` and `report()` there). It passes before the deletion; show it failing once by making the parser reject
`progress=` in a scratch edit, then revert. `reveal_refuses_unknown_and_exited_terminals` must pass unchanged.

- [ ] Write the pin and see it fail under the scratch edit. Delete the fields; the compiler lists the sites.
- [ ] Run `cargo test --workspace`; the counts must match the previous task's plus the new test.
- [ ] Commit: `refactor(jetty-core,jetty-term,jetty-server): delete fields nothing reads`, `Refs #203`.

### Task 8: Agent ids are typed in the model

**Issue:** #203 (jetty-core, the agent ids bullet, less `AdapterId::claude_code()`).

**Files:** Modify `crates/jetty-core/src/model.rs`, `activity.rs`; `crates/jetty-server/src/router/launch.rs`
(`launch_of`, `spawn_command`), `router/agents.rs` (`agent_terminal_started`), `router/agents/state.rs`.

**Requirement:** `Launch.agent` and `TerminalInfo.agent` hold a valid `AdapterId` or nothing. `launch_of` turns an
id core rejects into no agent, with the debug log `spawn_command` writes today; the terminal still starts. The second
validation in `spawn_command` and `agent_terminal_started` goes. Wire types do not change (plan 13 moves `AdapterId`
onto the wire side). `ActivityEntryId`'s field becomes private, with the accessors the other ids have.

**Tests:** `launch_of_drops_an_agent_id_core_rejects`, in `router/launch.rs`'s tests (state:
`launch_of_maps_the_spec`). Adversarial: empty, upper case, 65 bytes, a space; a valid id no adapter answers to is
kept. `launch_of_maps_the_spec` and `new_tab_with_carries_the_launch` (`lifecycle.rs`) must still pass.

- [ ] Write the test. Run `cargo test -p jetty-server launch_of`. Expected: a compile error, then a failing assert.
- [ ] Implement. Run `cargo test --workspace`; record the counts.
- [ ] Commit: `refactor(jetty-core,jetty-server): the model holds agent ids as AdapterId`, `Refs #203`.

### Task 9: Core's modules are private

**Issue:** #203 (jetty-core, last bullet; the protocol half is plan 13's).

**Files:** Modify `crates/jetty-core/src/lib.rs`, and each `use` line outside core that the compiler names.

**Requirement:** Every module of `jetty-core` is private and each public item has one path, the crate root. The
re-export list gains the items other crates import through a module today. The conformance suites get one public
module, `jetty_core::conformance`, behind the feature. Outside core, only `use` lines and paths change.

**Tests:** none new. The failing check is the build: after the modules go private, `cargo check --workspace
--all-targets` must fail and list each old path. The gate's test count must equal Task 8's.

**Interfaces:** `jetty_core::conformance::{adapter_conformance, session_store_conformance,
consent_store_conformance, client_state_store_conformance}`. A plan that adds a `jetty_core::<module>::` path after
this lands gets a compile error at its own gate.

- [ ] Make the modules private; record the errors. Fix each path. Run `scripts/check.sh`; record the counts.
- [ ] Commit: `refactor(jetty-core): modules are private; the crate root is the one public path`, `Refs #203`.

### Task 10: Closing

- [ ] **Rebase.** `git tag -f pre-rebase-backup/fix-core-persist HEAD`, then
  `git -c rerere.enabled=false -c rerere.autoupdate=false rebase main`.
- [ ] **Re-read what both sides changed.** List them with `git diff --name-only <merge-base> main` against this
  branch's files. Expect `crates/jetty-core/src/ports.rs` (plan 04), `use` lines in `jetty-agents`,
  `crates/jetty-server/src/router/` (plan 08) and `crates/jetty-term/src/program_status.rs` (plan 07). New
  `jetty_core::<module>::` paths from other plans show up as compile errors: fix them by Task 9's rule.
- [ ] **Gate.** Run `scripts/check.sh` on the rebased tree and record the counts.
- [ ] **Report.** The ledger of rulings. Closed by this branch: #197, #201, #202. Not closed: #203 and #196; list
  the bullets done for a comment on each. Follow-up issues to file: a lock on store files; a newtype for unix
  seconds; each invariant violation left open, with its seed; the `forget` sentence, if plan 04 did not take it. Hand
  plan 12 the notes under "Out of scope".
- [ ] **Do not land.** After the owner lands, close each issue by hand:
  `gh issue close <n> --comment "landed in <sha>"` (a `Fixes` line closes nothing until `main` is pushed).
