# UI App Split Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `ClientApp`'s state lives in types with private fields and narrow methods, the keyboard modes are one
type, and the window's file and socket work arrives through ports. Tests then drive the window through the same
frame functions eframe calls, and through the real server-message path.

**Architecture:**
- **Ports first.** The settings file's thread (today `app/persist.rs`) moves to `jetty-config`'s I/O half as
  `SettingsFile`. `jetty-ui` defines `SettingsPort`; `apps/client` wraps `SettingsFile` in it and injects it. The
  window's connector is injected too. `Connection` loses its type parameter and gains an in-memory pair, so a test
  app holds a real `Link::Live` and the `#[cfg(test)]` recorder goes.
- **State types, each in its own module with private fields:** `Mirror` (`src/mirror.rs`: the mirror of the
  server's model, and the layout), `PointerState` (`src/pointer.rs`), `SelectionState`, `WindowSettings`
  (`src/window_settings.rs`), `KeyMode` (`src/key_mode.rs`). `app/<name>.rs` stays the glue: `impl ClientApp`
  blocks that call their methods. A sibling module cannot write a private field, so the compiler holds the split.
- **One input owner.** `ClientApp::input_owner()` orders dialog, Overview, mode, input method and terminal in one
  place. Keys, the pointer, the input-method gate and one end-stale check read it.
- **Keys arrive paired.** A `Key` press and its `Text` are one unit before the mode chain.
- **The frame is callable without eframe or a GPU.** `logic` and `ui` call two frame functions; `panes()` is cut
  into an input-and-layout half that needs no renderer and a paint half. The test harness calls the same functions.
- **`conn.rs` becomes `conn/`:** state and loops, owned transport halves, the server process, connecting. End
  states arrive in-band as the channel's last item. The handshake is plan 13's `client_handshake`.
- **A ratchet.** A source-scan test (`src/layering.rs`, modelled on `crates/jetty-config/src/layering.rs`) lists
  the `ClientApp` fields assigned from more than one file. Each task shortens the list; Task 12 empties it.
- **Not changed:** the wire; `crates/jetty-ui/src/overview/` beyond the call sites these cuts move (plan 18);
  `command.rs` (plan 16); what any key, click or message does, except the rows in the table below.

**Tech Stack:** Rust 1.100, edition 2024; eframe/egui 0.38; crossbeam-channel 0.5. No new dependency.

**Spec:** issues #212, #213, #214; the structural bullets of #219, #229 and #231 that their hand-over comments
leave to plan 17; #140 (`conn.rs` half), #187 (`app/windows.rs` half), #158, #196 (the `jetty-ui` sleep census),
#348 (item 1), #220 (closed; its wider fix). Read each with `gh issue view <n> --comments`; the issue wins where
this plan is silent. Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`. **Binding:**
`docs/engineering/standards.md` §1.1, §1.3, §2, §3; ADR-0006 (vocabulary), ADR-0014 (one process per window).

## Owner decisions taken by this plan

| Decision | Today | This plan's choice, and why | Cost of choosing otherwise |
|---|---|---|---|
| Where the settings file's thread lives | `jetty-ui` starts the watcher and a writer thread itself (`app/persist.rs`). | `jetty-config`'s I/O half owns it as `SettingsFile`; `apps/client` builds it and injects a `SettingsPort`. `jetty-ui` then names no file call, and a scan test holds that. | Keep it in `jetty-ui` as a public adapter: no move, but D3's rule stays a convention. Put it in `apps/client`: a composition root holds a threaded service and its tests. |
| What the port speaks | Menu choices are `SettingChange` values; the dialog sends `SettingEdit`s. | `SettingEdit` (a catalogue key and a value) for both: one vocabulary, and `is_pending` is asked by key. `SettingChange` is deleted if Task 0 finds no user outside `jetty-ui`. | Keep both: every new menu-saved setting needs a variant in `jetty-config` and a counter in the writer. |
| An edit that breaks a paired key (#348 item 1) | `edit_text` checks only the keys an edit touches: an edit to `[keys]` that takes a profile's chord is accepted, and `[[profiles]]` fails at the next load. | `edit_text` refuses when the new text has an error in any key that had none before. | Check only named pairs: a future pair is missed the same way. |
| How the app holds its connection | `Link::Live(Connection<SocketTransport>)`; tests use `Link::Failed` and a recorder inside `send`. | `Connection` is one concrete type: the app's two channel ends and the shared state. Its threads are generic over the transport when spawned. `Connection::pair()` gives a test the other ends, with no thread and no wait. | `ClientApp<T: Transport>`: a type parameter on 30 `impl` blocks. A `dyn` link trait: tests run a fake, not `Connection`'s own send and drain. |
| Messages that arrive just before the connection ends | The app drains, then reads the state: a `WindowClosed` landing between the two closes the window with messages unhandled (an `OpenWindow` among them). | End states are the channel's last item, so every earlier message is handled first (#229). This is the one behaviour this plan changes on purpose. | Keep the out-of-band state: the race stays. |
| What a reconnect resets | A hand-kept list of about 35 assignments. It leaves the needs-you count, the panel and scrollbar drags, resize mode and menu mode. | `Mirror`, `PointerState` and `SelectionState` are replaced whole: the needs-you count is 0 until the new server says, and every drag ends. Modes tied to a terminal end; menu mode stays (it belongs to the window). | Clear menu mode too: a menu open during a restart closes under the user's hand. Keep the count: a stale number from the old server. |
| `Key` and its `Text`, and the keypad plan | Separate events through the mode chain; the router, the search bar and menu mode each drop "the text of the key I took". The keypad plan (`2026-12-10-keypad-and-modifiers.md`) tags each event before the same chain. | Pair once, before the chain; the keypad tag rides on the pair. **The keypad plan lands first** (it is running now); Task 8 re-reads its `handle_keys` and `KeyRouter::route`. | This plan first: the keypad branch rebases across a rewritten `handle_keys` and re-derives where `tag` is called. |
| The name of the model mirror | The roadmap called it `Session`. ADR-0006 fixes "session" as what a terminal runs (`SessionId` and `SessionView` are used in the same files), and core.md binds code to that vocabulary. | `Mirror` (`crate::mirror`, field `ClientApp::mirror`): the window's mirror of the server's model. One word, no clash. `app/session.rs` keeps its file name (the connection's lifecycle); its doc already says what it holds. | `Session`: two meanings of one ADR-0006 word in the same files. `WindowModel`: reads as the model of a window, which is `jetty-core`'s. |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh ui-app-split`. Never commit on `main`. This session does
  not land: the owner lands with `scripts/land.sh`. TDD: every new check is shown failing once before it is
  trusted. The gate is `scripts/check.sh`; report counts ("Passed: N, Failed: 0"), never "tests pass".
- Conventional Commits scoped by crate (`refactor(jetty-ui): …`, `refactor(jetty-config): …`,
  `refactor(jetty-client-app): …`). Stage by path. `Fixes #212`, `#213`, `#214`, `#158` and `#348` go on the commit
  each task names. Commits for #219, #229, #231, #140, #187 and #196 say `Refs #<n>`.
- Keep a ledger of rulings (each deviation from this plan, the reason, the cost if wrong). Report it at the end.
- **A restructuring.** One cut per task. Every task leaves `cargo test -p jetty-ui` and the gate green. No
  behaviour change beyond the decisions table. A user-visible difference found on the way is first pinned by a test
  of today's behaviour, then recorded as a ruling; it is never a silent fix. A bug found is a new issue. A pure
  move changes no test body; a test whose expectation must change is named in the ledger with the reason.
- Standards: `jetty-ui` does no file or process I/O on the UI thread and builds no adapter (D3, §1.3);
  `thiserror` in libraries; no `unwrap`/`expect` outside tests; nothing blocks the render loop (a port call
  queues and returns); no per-frame allocation added on the key or pointer path; time comes in as an argument;
  no sleep as a synchronisation point in a new or moved test; ADR-0006 vocabulary; a file past about 400 lines
  of non-test code is cut, or the reason is in the ledger.
- D3 changes a rule the standards state: Task 2 edits that one sentence of §1.1 in the same commit; plan 12 owns
  the rest. The wire does not change: if a task finds it must, stop and ask the owner.
- No measurement steps. A cost that cannot be argued away is a `perf` issue for plan 19, filed in the closing
  task. Known candidates: one boxed call per message in `Connection`; the paired-key buffer.
- `tests/e2e` (`jetty-e2e`, plan 15) uses `jetty-ui`'s connection. Tasks 3, 10 and 14 build it
  (`cargo test -p jetty-e2e --no-run`) before they commit, and change its call sites in the same commit.
- Plan 18 runs next and relies on the Interfaces of Tasks 4, 5 and 7: a name changes only with a ledger ruling.

## Review Focus

1. **A workspace view that drops a terminal.** Every per-terminal map must forget it and its renderer state must
   be queued for removal; a selection, a drag and a mode on it must end. *Pinned in Task 4.*
2. **A reconnect while something is held:** a drag, a reported press, a mode, a dialog and a queued paste, then
   `reset`. Nothing of the old connection may send to the new one. *Pinned in Tasks 5 and 7.*
3. **A Save's read-back and a reload in one frame (#337, fixed).** The move to `SettingsFile` must keep "reads
   reach the window in the order they were made". *Pinned in Task 1 by the moved tests, unchanged.*
4. **Input the owner did not take:** a release owed to a terminal when a dialog, the Overview or a mode takes
   over; a preedit showing when a mode begins by mouse; the press that ends a mode, and its text. *Tasks 7 and 8.*
5. **The frame order:** the preview's hold before the pane pass, panels before pane widgets, the input method
   after the pointer. A reordering must fail a test. *Pinned in Task 9, shown once by a deliberate swap.*

## Out of scope

- **Plan 13 (`wire-boundary`):** the split-ratio limits copied in three crates (#229); the handshake itself.
  **Plan 14 (`platform-seam`):** the activation token for New Window and its GNOME and KWin check (#219).
  **Plan 16 (`ui-commands`):** `command.rs`, the menus, `WindowFacts`. This plan consumes them.
- **Plan 18 (`ui-overview`):** everything under `src/overview/`, moving `route_update` into `src/mirror.rs`, the
  Overview card called a "panel" (#231's naming bullet), `WindowTarget`'s place.
- **Plan 19 (`perf-review`):** `open_window` and `xdg-open` on the UI thread and the `seqs` buffer (#219); the
  activity panel's and the font drop-down's per-frame costs (#231).
- **Plan 12 (`review-docs`):** standards §1.1 beyond the one sentence, and §1.2's description of `jetty-ui`.
- **The keypad plan (#331):** keypad keys, the extra modifiers, `mouse_mods` renamed `egui_mod_bits` (#229).
- **#337 and #334 are closed** (fixed in `7022fe13` and `6adad429`); Tasks 1 and 5 keep their tests unchanged.
  Not touched: #140's other half (`tools/jetty-latency-probe/src/target.rs`) and #187's server half (plan 15).
- **#347 stays open.** The watcher's debounce and symlink re-targeting need a seam inside
  `crates/jetty-config/src/io/watch.rs`. The port here makes the window testable without inotify, not the watcher.
- **#219's naming bullets, in part:** pure models that stay under `app/` (`ImeUi`, `FocusReport`, `banner`), the
  `*_view` file names and the five meanings of "focus". Task 14 writes the rule once; the renames are a follow-up
  issue filed by Task 15.

---

## Task 0: Pre-flight

- [ ] Create the worktree. Run `scripts/check.sh`; stop if it is not green. Record the counts, and every answer below, in the ledger.
- [ ] Confirm the predecessors have landed; stop and tell the owner if one has not.
      Plan 13: `git grep -n 'fn client_handshake\|Synced' crates/jetty-protocol/src`. Plan 16: `git grep -n 'struct WindowFacts\|struct CommandSpec' crates/jetty-ui/src/command.rs`.
      Plan 15: `git grep -n 'jetty-e2e' Cargo.toml tests/e2e/Cargo.toml`; `git grep -n 'fn for_tests' crates/jetty-server/src`.
      Plans 05 and 11: `git grep -n 'pub fn edit_text\|pub fn watch_changes' crates/jetty-config/src`. Not required: plan 14 (`git grep -n 'fn replace_file' crates/jetty-platform/src`)
      and the keypad plan (`git grep -n 'struct KeyTagger' crates/jetty-ui/src`); if that has not landed, ask the owner which goes first.
- [ ] Read each predecessor's plan file and execution record (`2026-12-10-review-13-*`, `-15-*`, `-16-*`, the
      keypad plan). Record which tasks below they did, changed or made unnecessary: what `jetty-e2e` names
      (`git grep -n 'jetty_ui::' tests/e2e`); whether `conn.rs` calls `client_handshake`; what plan 16 changed
      in `app/commands.rs`, `app/keys.rs` and the menu-mode files; where `KeyTagger::tag` is called.
- [ ] Re-locate what the tasks name:
      the field count, `awk '/^pub struct ClientApp/,/^}/' crates/jetty-ui/src/app.rs | grep -cE '^\s+[a-z_0-9]+: '` (95 at `0d7ac49b`, one of them the test recorder);
      the `impl` blocks, `git grep -c '^impl ClientApp\|^impl eframe::App for ClientApp' crates/jetty-ui/src` (30 in 28 production files);
      `grep -rn 'fn reset\|fn handle\|fn set_workspace\|fn logic\|fn ui\|fn panes\|fn handle_keys\|struct SettingsWriter' crates/jetty-ui/src/app.rs crates/jetty-ui/src/app`;
      the recorder, `git grep -n 'recorded\.' crates/jetty-ui/src` (12 lines, 5 inside production functions);
      the scripted transport, `grep -n 'struct Fake\|struct Gate' crates/jetty-ui/src/conn.rs`; plan 10's key
      type, `git grep -n 'enum ViewKey' crates/jetty-render/src`; a test `eframe::Frame` (`_new_kittest` in the
      pinned eframe's `src/epi.rs`).
- [ ] Take the census the ratchet starts from: for each field, the non-test files under `app.rs` and `app/` that
      assign it or a path under it (`=`, `+=`, `-=`, `|=`, or `mem::take`, `replace`, `swap` of it). At
      `0d7ac49b`, 26 fields have more than one (`geom` 6, `selection` 5; `pending_span`, `pending_paste`, `detached` 4).
- [ ] Confirm each issue's claim; drop or adjust the task if it no longer holds, with a ruling:
      #214: `grep -n -A1 'cfg(test)' crates/jetty-ui/src/app.rs crates/jetty-ui/src/app/view_settings.rs`.
      #213: `grep -n -B4 'fn allowed' crates/jetty-ui/src/app/ime.rs`; `grep -rn 'fn mode_ends\|fn end_stale' crates/jetty-ui/src/app`.
      #229, #140: `grep -n 'fn stop_server\|pub current' crates/jetty-ui/src/conn.rs crates/jetty-ui/src/search.rs`; `wc -l crates/jetty-ui/src/conn.rs` (1662).
      #196: `git grep -c 'thread::sleep' crates/jetty-ui` (19 in `conn.rs`'s tests, 7 in three other test files).
      #219, #231, #158, #187: `grep -rn 'self.settings = \|&mut self.settings' crates/jetty-ui/src/app`; `grep -c '^pub mod' crates/jetty-ui/src/lib.rs` (34);
      `wc -l crates/jetty-ui/src/app/dialogs.rs crates/jetty-ui/src/app/windows.rs` (1670, 668).
      #348, #220: `edit_text`'s doc in `crates/jetty-config/src/schema/edit.rs`; `git grep -ln 'SettingChange' -- crates apps tools`;
      `git grep -n 'swallow_text_of\|suppress_text' crates/jetty-ui/src`.
- [ ] Read `press` in `crates/jetty-ui/src/app/pointer.rs`: can two drags be on at once? Read `LaunchQueue`
      (`app/windows.rs`) and `RevealWait` (`app/raise.rs`): list where the two token waits differ.

## Task 1: The settings file's thread moves to `jetty-config`

- **Issue:** #214 (first half of the settings port), #196 and #231 (the settings test sleeps).
- **Files:** Create `crates/jetty-config/src/io/settings_file.rs`. Modify `crates/jetty-config/src/io.rs`, `lib.rs`,
  `schema.rs`; `crates/jetty-ui/src/app/persist.rs` (keeps `held_during_drag`, `hold_pending`), `app.rs`,
  `app/settings_view.rs`, `app/view_settings.rs`. Test: moved from `crates/jetty-ui/src/app/persist/tests.rs`.
- **Requirement:** The writer thread, its jobs, the debounce, the coalescing, the pending counts and the
  watcher's signal live in `jetty-config`. It takes a wake callback, not an `egui::Context`, and its save delay
  as an argument. `jetty-ui` still builds it in this task. The order of reads (#337) is unchanged. No test of it
  sleeps: a barrier job answers when every job queued before it is done.
- **Interfaces:**
  - `SettingsFile::start(path: &Path, base: Settings, save_delay: Duration, wake: Box<dyn Fn() + Send + Sync>) -> Result<SettingsFile, ConfigError>`
  - `save(&self, edits: Vec<SettingEdit>)`, `save_now(&self, edits: Vec<SettingEdit>) -> bool`,
    `try_read(&self) -> Option<FileRead>`, `is_pending(&self, key: &str) -> bool`,
    `take_errors(&self) -> Vec<ConfigError>`, `settle(&self)` (the barrier; it blocks its caller).
  - `FileRead { Reload(Loaded), Saved(SaveOutcome) }`, `SaveOutcome { Written(Loaded), Failed { error: ConfigError,
    file: Loaded } }`: data only, in the schema half. All at `jetty_config`'s root.
- **Tests:** the tests of `app/persist/tests.rs` move with the code and keep their names and assertions; only
  their waits change (`settle` replaces the `while pending { sleep }` loops there and in `view_settings.rs`). New:
  `a_barrier_answers_after_every_earlier_job` (state: the moved tests' temp-file helper; adversarial: a barrier
  behind a debounced change, behind a failing write, and after the thread stopped), and
  `nothing_is_written_before_the_delay`, with a delay the test never lets pass (it replaces the two "sleep, then
  assert the file was not written" tests in `app/settings_view/tests.rs`).
- [ ] Write the two new tests. Run `cargo test -p jetty-config settings_file`; expect a compile failure. Move the
      code and the tests; make `jetty-ui` call the new type. Run `cargo test -p jetty-config` and
      `cargo test -p jetty-ui`; record counts. Check: `git grep -n 'thread::sleep' crates/jetty-ui/src/app` prints nothing.
- [ ] Commit: `refactor(jetty-config): the settings file's thread moves to the io half` (`Refs #214`, `Refs #196`, `Refs #231`).

## Task 2: A settings port, injected from `apps/client`

- **Issue:** #214 (the settings port; `$HOME` read twice), D3.
- **Files:** Create `crates/jetty-ui/src/settings_port.rs`, `crates/jetty-ui/src/layering.rs` (`#[cfg(test)]`).
  Modify `crates/jetty-ui/src/app.rs` (`AppOptions`, `new`), `app/settings_view.rs`, `app/view_settings.rs`,
  `app/test_support.rs`, `lib.rs`; `apps/client/src/main.rs`; `docs/engineering/standards.md` (one sentence, §1.1).
- **Requirement:** `ClientApp::new` starts no thread and no watch for settings: it is given the port. The home
  folder arrives in `AppOptions` (one read, in `apps/client`). No non-test code in `jetty-ui` names `std::fs`,
  `std::process`, `std::env::var`, `jetty_config::io`, `load`, `watch`, `watch_changes`, `write_setting`,
  `write_settings` or `SettingsFile`. The test app gets a fake port; `recorded.saved` and `settings_tx` go.
- **Interfaces** (`crates/jetty-ui/src/settings_port.rs`, re-exported at the crate root):
  ```rust
  pub trait SettingsPort {
      fn save(&self, edits: Vec<SettingEdit>);               // queued; written together after the adapter's delay
      fn save_now(&self, edits: Vec<SettingEdit>) -> bool;   // the dialog's Save; answered by one FileRead::Saved
      fn try_read(&self) -> Option<FileRead>;                // reloads and read-backs, in the order they were made
      fn is_pending(&self, key: &str) -> bool;               // a queued or running write names this catalogue key
      fn take_errors(&self) -> Vec<ConfigError>;
      fn set_wake(&self, wake: Box<dyn Fn() + Send + Sync>); // called from any thread when there is something to read
  }
  ```
  `AppOptions::settings_port: Box<dyn SettingsPort>`; `AppOptions::home: Option<String>`. `settings` and
  `settings_path` stay (the path is a value the Open config.toml launch sends; the UI never opens it).
- **Tests:**
  - `the_ui_names_no_file_or_process_io` in `layering.rs`. State: the crate's source files, read the way
    `crates/jetty-config/src/layering.rs` reads its own. Adversarial: a `use` that renames the item; a name inside
    a comment (ignored); the test module at the foot of a production file (ignored from `#[cfg(test)]` on).
  - `a_port_that_cannot_write_says_so`: `ClientApp::for_test()` with a fake whose `save_now` returns `false`,
    beside the `WRITER_STOPPED` test in `app/settings_view/tests/save_after_close.rs`. Adversarial: Save twice.
  - The tests of `app/settings_view/tests.rs` keep their meaning; `feed_settings`, `reload_file` and `take_saved`
    (`app/test_support.rs`) keep their names and use the fake.
- [ ] Write the scan test. Run `cargo test -p jetty-ui the_ui_names_no_file`; expect it to list `app.rs`,
      `app/persist.rs` and `app/view_settings.rs`.
- [ ] Define the port; write the adapter in `apps/client` (a thin `impl SettingsPort` over `SettingsFile`); inject
      it and `home`; give the test app the fake. Edit the standards sentence. Run `cargo test -p jetty-ui`,
      `cargo test -p jetty-client-app`, `scripts/check.sh`; record counts.
- [ ] Commit: `refactor(jetty-ui): settings arrive through an injected port` (`Refs #214`).

## Task 3: A connection the app is given, and tests through `handle`

- **Issue:** #214 (the socket adapter, the recorder, the server-message path); plan 11's ruling R3.
- **Files:** Create `crates/jetty-ui/src/app/session_tests.rs`. Modify `crates/jetty-ui/src/conn.rs`, `handoff.rs`,
  `app.rs` (`Link`, `send`, `conn_state`, `AppOptions`), `app/session.rs`, `app/dialog_slot.rs`,
  `app/settings_view.rs`, `app/test_support.rs`, `lib.rs`; `apps/client/src/main.rs`; `tests/e2e` call sites.
- **Requirement:** `Connection` has no type parameter. The window is given a connector and never calls
  `connect_or_start_server` itself. `ClientApp::for_test()` holds `Link::Live` over `Connection::pair()`, ready,
  so `send`, `drain`, `handle` and `conn_state` run their production bodies. `test_support::Recorded` and every
  `#[cfg(test)]` statement inside a production function are gone (R3's override with them). A test that needs no
  connection asks for that (`for_test_offline`); one whose expectation changes because offline sends are no
  longer recorded is a ledger line.
- **Interfaces:**
  - `pub struct Connection`, with today's methods; `Connection::new` and `traced` keep their arguments.
  - `#[cfg(test)] pub(crate) fn Connection::pair() -> (Connection, Peer)`; `Peer::deliver(&self, ServerMsg)`,
    `Peer::ready(&self, proto: u32)`, `Peer::end(&self, ConnState)`, `Peer::sent(&self) -> Vec<ClientMsg>`.
  - `pub type Connect = Arc<dyn Fn(ConnectRequest) -> Result<Connection, UiError> + Send + Sync>`; `ConnectRequest`
    carries what `spawn_connect` passes to `connect_or_start_server` today, without the start function.
    `AppOptions::connect: Connect` replaces `AppOptions::start_server`.
- **Tests** (in `app/session_tests.rs`; state from `ClientApp::for_test()` and `split`, `with_scratch`, `term`,
  `term_view` in `app/test_support.rs`; a message goes in with `Peer::deliver` and the frame's own `drain`):
  - `a_message_sent_while_ready_reaches_the_peer_and_one_sent_offline_does_not`.
  - `an_update_for_a_terminal_not_in_view_is_acknowledged_and_dropped`. Adversarial: the preview's terminal; a
    terminal the Overview stopped previewing.
  - `a_selected_text_answer_goes_to_the_target_that_asked` (extends `answers_go_to_their_targets_in_order` in
    `app/session.rs`'s tests to the app). Adversarial: an empty answer; an answer nobody asked for.
  - `a_failed_connect_shows_its_reason_and_a_restart_connects_again`, with a connector that fails once.
  - `production_functions_carry_no_test_hooks` (`layering.rs`): in `app.rs` and `app/*.rs`, `#[cfg(test)]` stands only on a `mod` line or a test-support `impl`.
- [ ] Write the tests. Run `cargo test -p jetty-ui session_tests`; expect a compile failure naming `Connection::pair`.
- [ ] Make `Connection` concrete (its threads take the transport; the handle keeps a boxed stop function), add
      the pair, inject the connector, move the harness onto it, delete `Recorded`. Run `cargo test -p jetty-ui`,
      `cargo test -p jetty-e2e --no-run`, `scripts/check.sh`; record counts. `git grep -n 'recorded' crates/jetty-ui/src` prints nothing.
- [ ] Commit: `refactor(jetty-ui): the window is given its connector; the test recorder is gone` (`Refs #214`).

## Task 4: `Mirror`

- **Issue:** #212 (the model mirror and layout), #214 (`set_workspace` under test), #219 (the pane tuple).
- **Files:** Create `crates/jetty-ui/src/mirror.rs`. Modify `crates/jetty-ui/src/app.rs`, `app/session.rs`,
  `app/test_support.rs` (`show` goes through `set_workspace`), `layering.rs`, and every `app/*.rs` that reads
  `ws`, `terms`, `geom`, `focused`, `active_layout`, `tab_decos`, `closed`, `busy`, `statuses`, `activity`,
  `ratios`, `resizes`, `needs_you`, `scroll_fades` or `stopped_previews`.
- **Requirement:**
  - `Mirror` owns those fields, all private, and is `Default`. `reset` replaces it in one assignment and hands
    the old one's view keys to the renderer's removal queue.
  - `set_workspace` is its method: it prunes every per-terminal map, applies the ratio overrides, derives the
    active layout and the tab decorations, and returns what the app must act on (the terminals gone, whether the
    workspace changed, whether the scratch terminal turned shown). Nothing derived is refreshed from outside.
  - Pane geometry is `PaneRect`, and the shown scratch terminal is its own field: "scratch is last" holds only
    inside the method that yields panes in paint order. One method invalidates the layout (9 sites today).
- **Interfaces** (plan 18 relies on these):
  - `pub(crate) struct Mirror` in `crate::mirror`, `#[derive(Default)]`; the field is `ClientApp::mirror`.
  - `Mirror::workspace(&self) -> Option<&WorkspaceView>`, `has_workspace(&self) -> bool`,
    `in_workspace(&self, term: TerminalId) -> bool`, `focused(&self) -> Option<TerminalId>`,
    `term(&self, t: TerminalId) -> Option<&TermView>`, `term_mut(&mut self, t: TerminalId) -> Option<&mut TermView>`,
    `stopped_previews(&self) -> &[TerminalId]`, `stop_preview(&mut self, term: TerminalId)`.
  - `pub(crate) struct PaneRect { pub term: TerminalId, pub grid: egui::Rect, pub outer: egui::Rect }`;
    `Mirror::panes(&self) -> impl Iterator<Item = &PaneRect>` (the tab's panes, then the scratch pane).
  - `ClientApp::update_route` (`app/overview.rs`) still calls `overlay::route_update`, with `Mirror`'s answers;
    plan 18 moves `route_update` into `crate::mirror`.
- **Tests** (in `mirror.rs`; the builders `split`, `with_scratch`, `term`, `term_view` of `app/test_support.rs`
  need no app and move to a `#[cfg(test)]` module both files use):
  - `a_terminal_missing_from_the_new_view_is_forgotten_everywhere`. Adversarial: it had a status, a seen mark, an
    open activity panel, a pending resize, a scroll fade and a busy flag; it is the scratch terminal turned hidden
    (kept, by today's rule); it moved to another tab of the same workspace (kept).
  - `a_view_with_an_invalid_layout_keeps_its_tabs_and_has_no_layout`;
    `ratio_overrides_survive_a_view_and_die_with_their_split`; `a_reset_session_answers_like_a_new_one`
    (adversarial: the needs-you count, a decision row; stopped previews).
  - In `app/session_tests.rs`, `a_workspace_view_ends_what_pointed_at_a_gone_terminal` (Review Focus 1): a
    selection, a selection drag and select mode on a terminal the next view drops.
  - `no_app_field_is_assigned_from_two_files` in `layering.rs`, with an allow-list of what is still shared.
    Adversarial: a field whose name is a prefix of another's (`focus`, `focused`).
- [ ] Write the `Mirror` tests. Run `cargo test -p jetty-ui mirror::`; expect a compile failure. Move the
      fields and `set_workspace`; follow the compiler through `app/`. Then `PaneRect`.
- [ ] Write the ratchet test with an empty allow-list; see it fail; fill the list with exactly what it reports.
- [ ] Structural check: `git grep -n 'geom\.valid = \|self\.ws = ' crates/jetty-ui/src/app` prints nothing. Run
      `cargo test -p jetty-ui`, `scripts/check.sh`; record counts and the allow-list's length.
- [ ] Commit: `refactor(jetty-ui): Mirror owns the window's copy of the model and the layout` (`Refs #212`, `Refs #214`, `Refs #219`).

## Task 5: `PointerState` and `SelectionState`

- **Issue:** #212 (the five drags; `self.selection =` at 13 sites).
- **Files:** Create `crates/jetty-ui/src/pointer.rs`; extend `crates/jetty-ui/src/selection.rs`. Modify
  `crates/jetty-ui/src/app.rs`, `app/pointer.rs`, `app/drags.rs`, `app/scratch.rs`, `app/scrollbar_view.rs`,
  `app/select_mode.rs`, `app/session.rs`, `app/commands.rs`.
- **Requirement:** `PointerState` owns the separator, panel-edge, scrollbar, scratch-edge and selection drags,
  the reported presses, the last reported cell, the click counter and the wheel remainder. If Task 0 found that
  no two drags coexist, the drags are one enum; otherwise a struct, and the pair that coexists is a ledger line.
  `SelectionState` owns the selection, the pending word-span request, the copy targets and the queued paste. Both
  are `Default`, and `reset` replaces both. "End every drag" is one method. A drag tied to a tab or terminal ends
  when its owner goes, by one check (plan 11's separator fix, #279, stays).
- **Interfaces:** `pub(crate) struct PointerState` in `crate::pointer` (field `ClientApp::pointer`), with
  `dragging(&self) -> bool`; `pub(crate) struct SelectionState` in `crate::selection` (field `ClientApp::selection`).
- **Tests:** `app/pointer_tests.rs` (driving `press_at`, `move_to`, `release_at`, `lose_release`, `press_button`)
  passes unchanged. New in `app/session_tests.rs`: `a_reconnect_ends_every_drag_and_forgets_every_held_press`
  (Review Focus 2). State: `for_test()`, `show(split(…))`, a press held in a reporting terminal (the fixture of
  the reported-press tests in `pointer_tests.rs`). Adversarial: a panel-edge drag and a scrollbar drag (`reset`
  leaves both today); a queued paste; a span answer from the new connection carrying the old request's id.
- [ ] Write the test. Run `cargo test -p jetty-ui a_reconnect_ends_every_drag`; expect the panel-edge and scrollbar
      cases to fail. Move the state; shorten the allow-list. Run `cargo test -p jetty-ui`; record counts. Check:
      `git grep -n 'sep_drag\|panel_drag\|scroll_drag\|sel_drag' crates/jetty-ui/src/app.rs` prints nothing.
- [ ] Commit: `refactor(jetty-ui): PointerState and SelectionState own the drags, presses and selection` (`Refs #212`).

## Task 6: `WindowSettings`

- **Issue:** #212 (the settings type), #219 (a setting held three ways), #348 item 1.
- **Files:** Create `crates/jetty-ui/src/window_settings.rs`. Modify `crates/jetty-config/src/schema/edit.rs` (and
  `lib.rs` if `SettingChange` goes); `crates/jetty-ui/src/app.rs`, `app/settings_view.rs`, `app/view_settings.rs`,
  `app/persist.rs` (deleted when empty), `app/drags.rs`, `app/view.rs`.
- **Requirement:**
  - `edit_text` refuses an edit after which a key that had no error has one. Its own commit, first.
  - `WindowSettings` owns the file's values as last read, this window's overrides (zoom, a tab style or position
    not yet written, the panel width during a drag, the dialog's preview), the port, the pending Save and the
    config errors. Readers ask it for the value in effect; nothing else stores a copy (`tab_style`,
    `tab_position` and `font_px` leave `ClientApp`). A reload goes in through one method, which keeps an override
    whose write is pending. Menu choices are saved as `SettingEdit`s by catalogue key.
- **Tests:**
  - `an_edit_that_breaks_another_key_is_refused`, in `edit.rs`'s `tests` beside `an_edit_into_a_still_broken_table_is_refused`
    (uses `edit(key, value)` there). Adversarial: `[keys]` takes a profile's chord; an edit removes the profile
    `default_profile` names; the other key already had an error (accepted, as today); an edit that repairs the pair.
  - In `window_settings.rs`, on Task 2's fake port: `a_reload_keeps_a_value_whose_write_is_pending` (the cases
    of `zoom_is_per_window` in `app/view_settings.rs` and of `held_during_drag` in `app/persist/tests.rs`),
    `closing_the_dialog_puts_the_preview_back`, `a_reload_during_a_panel_drag_keeps_the_dragged_width`.
    Adversarial: a reload carrying the value just written; a failed Save after a reload applied.
- [ ] Write the `edit_text` test. Run `cargo test -p jetty-config an_edit_that_breaks`; expect the edit accepted.
      Fix. Commit: `fix(jetty-config): edit_text refuses an edit that breaks a paired key` (`Fixes #348`).
- [ ] Write the `WindowSettings` tests; see them fail to compile; move the state; shorten the allow-list.
- [ ] Structural check: `git grep -n 'tab_style:\|tab_position:\|font_px:' crates/jetty-ui/src/app.rs` prints
      nothing. Run `cargo test -p jetty-ui`, `scripts/check.sh`; record counts.
- [ ] Commit: `refactor(jetty-ui): WindowSettings owns the settings and this window's overrides` (`Refs #212`, `Refs #219`).

## Task 7: `KeyMode` and `input_owner()`

- **Issue:** #213 (the restructuring), #229 (`SearchBar::current`, `MarkMode::anchor`), #231 (`mode_ends`' bools).
- **Files:** Create `crates/jetty-ui/src/key_mode.rs`. Modify `crates/jetty-ui/src/app.rs`, `app/keys.rs`,
  `app/modes.rs`, `app/menu_mode.rs`, `app/search.rs`, `app/select_mode.rs`, `app/ime.rs`, `app/pointer.rs`,
  `app/session.rs`, `search.rs`, `select_mode.rs`.
- **Requirement:**
  - `KeyMode` holds what a mode needs while it is on. What outlives a mode stays outside it (the search request
    ids in `SearchSlot`, menu mode's Alt-tap state). Entering a mode is one method, which ends the one before;
    `end_modes` and its five `&mut` arguments go.
  - `ClientApp::input_owner()` is the only place that orders dialog, Overview, mode, input method and terminal.
    `handle_keys`, `pointer`, the input-method gate (`ime::allowed` loses its eight flags) and one
    `end_stale_mode` read it; that check replaces `mode_ends` and the four `end_stale_*` functions.
  - `SearchBar::current` and `MarkMode::anchor` are private; their methods keep the bar's status in step.
    `reset` ends the modes tied to a terminal or tab and keeps menu mode (decision row).
- **Interfaces** (plan 18 relies on these); the field is `ClientApp::mode`:
  - `pub(crate) enum KeyMode { Normal, Menu(..), Resize(TabId), Search(..), Select(..) }` in `crate::key_mode`.
  - `pub(crate) enum InputOwner { Dialog, Overview, Mode, Ime(TerminalId), Terminal(TerminalId), Nobody }`;
    `ClientApp::input_owner(&self) -> InputOwner`. `Terminal` is the scratch terminal when it has the keyboard.
- **Tests:**
  - `the_higher_owner_wins`, in `app/keys.rs`'s tests beside `entering_a_mode_ends_the_others` (unchanged). State:
    `for_test()` with a workspace, then a dialog, the Overview, each mode and a preedit, two at a time. Adversarial:
    a server-opened dialog during select mode; the Overview opened by mouse in resize mode (#278's test stays); a
    preedit showing when a menu click begins a mode; the scratch terminal with the keyboard; no workspace.
  - `a_mode_ends_when_its_owner_goes`: the cases of the two `mode_ends` tests in `app/modes.rs`, driven through
    the app. Adversarial: window focus lost; the mode's terminal moved to another tab.
  - `the_input_method_runs_only_when_a_terminal_owns_the_keys` (the gate's cases in `app/ime_tests.rs`);
    `a_press_over_a_pane_reaches_no_terminal_while_the_overview_owns_input` (`app/pointer_tests.rs`).
- [ ] Write the tests. Run `cargo test -p jetty-ui the_higher_owner_wins`; expect a compile failure. Introduce
      the enum and `input_owner`; follow the compiler; shorten the allow-list.
- [ ] Structural check: `git grep -n 'fn end_stale_\|fn mode_ends\|fn end_modes' crates/jetty-ui/src` shows one
      function; `git grep -n 'g\.menu\|g\.resize\|g\.select\|g\.search' crates/jetty-ui/src/app/ime.rs` prints
      nothing. Run `cargo test -p jetty-ui`, `scripts/check.sh`; record counts.
- [ ] Commit: `refactor(jetty-ui): one KeyMode and one input owner` (`Fixes #213`, `Refs #229`, `Refs #231`).

## Task 8: A key press and its text travel together

- **Issue:** #220 (closed; the wider fix plan 11 left here).
- **Files:** Modify `crates/jetty-ui/src/input_router.rs`, `search.rs`, `menu_keys.rs`, `select_mode.rs`,
  `app/keys.rs`, `app/search.rs`, `app/select_mode.rs`, `app/menu_mode.rs`, `app/ime.rs`; `key_tags.rs` if the
  keypad plan has landed. Test: `input_router.rs`'s tests, `app/key_text_tests.rs`.
- **Requirement:** One pure function turns a frame's events into units: a press with the `Text` that follows it
  in the same frame, a text with no press (an input-method commit), or any other event. Every consumer in the
  chain takes or passes a whole unit. `KeyRouter::swallow_text_of`, the router's `suppress_text`, and the search
  bar's and menu mode's own text suppression go. Plan 11's rulings hold: a `Text` arriving in a later frame than
  its press is typed (R10, R15); a text key with no text is dropped (#220). The keypad tag, where present, is
  part of the unit and is consumed with it. The buffer of units is reused across frames.
- **Tests:** `app/key_text_tests.rs` and the router's tests pass with unchanged expectations, as does the keypad
  plan's `keys_a_mode_takes_still_consume_their_records`. New in `input_router.rs`:
  `a_press_is_paired_with_the_text_that_follows_it`. Adversarial: a dead-key press with no text; two presses then
  one text; a repeat with its text; text longer than `MAX_KEY_TEXT`; an `Ime` event or a release between a press
  and its text. New in `app/key_text_tests.rs`: `the_press_that_ends_any_mode_types_nothing`, one case per mode,
  a dialog and the Overview (today only the search bar and select mode are covered).
- [ ] Write the tests. Run `cargo test -p jetty-ui a_press_is_paired`; expect a compile failure. Run
      `the_press_that_ends_any_mode` on the old chain and record which cases leak (each a ruling and a new issue).
- [ ] Implement. Structural check: `git grep -n 'swallow_text_of\|suppress_text' crates/jetty-ui/src` prints
      nothing. Run `cargo test -p jetty-ui`; record counts.
- [ ] Commit: `refactor(jetty-ui): a key press and its text are one unit before the mode chain`.

## Task 9: The frame without eframe or a GPU

- **Issue:** #214 (`panes()`, the harness), #219 (event builders defined four times), #218's shared headless frame.
- **Files:** Modify `crates/jetty-ui/src/app.rs` (`logic`, `ui`), `app/view.rs` (`central`, `panes`),
  `app/test_support.rs`, and the tests that call its frame helpers (`app/ime_tests.rs`, `app/overview_tests.rs`,
  `app/preview_hold_tests.rs`, `app/view.rs`'s `chrome_frame`, the dialogs tests' `dialog_at`).
- **Requirement:**
  - `logic` and `ui` each call one frame function that takes what eframe gives as arguments. Steps that need the
    `eframe::Frame` take the one given; if Task 0 found no way to build a test `Frame`, they take an `Option`.
  - `panes()` is, in today's order: renderer changes (needs the render state); input and layout (needs none:
    focus hold, geometry, the preview's hold, panels, pane widgets, pointer, selection, highlights, the input
    method); prepare and paint (needs the render state); the overlays. With no render state the two renderer
    steps are skipped; production always has one.
  - The harness has one way to run a frame, and it calls those functions; `window_frame`, `key_frame`,
    `shown_frame`, `hidden_frame` and `overview_frame` become arguments to it or go. Event builders exist once.
- **Tests:** #218's test-gap bullet, the half plan 16 left here: the tab's drag and drop and its middle click each
  get a test on the one frame entry. State: two tabs from `with_workspace`, and the pointer helpers of
  `tabs/tests.rs`. Adversarial: a release outside the bar; a middle click on the only tab; a drag that ends on its
  own slot. Every test that used a frame helper passes; an expectation that changes because the frame now runs
  steps its helper skipped is a ledger line. New in `app/session_tests.rs`: `a_frame_runs_the_windows_order`
  (Review Focus 5). State: a preview hold released in the same frame as a pane resize (the fixture of
  `app/preview_hold_tests.rs`); a click where the scratch terminal covers an activity panel (the panel fixture of
  `app/pointer_tests.rs`); a preedit whose cursor rect follows this frame's geometry (`app/ime_tests.rs`).
- [ ] Write the test on the new harness entry. Run `cargo test -p jetty-ui a_frame_runs`; expect a compile failure.
- [ ] Cut `logic`, `ui` and `panes`; move the harness; delete the re-implemented helpers. Then swap two steps of
      `panes` by hand; record the test that fails; undo. Run `cargo test -p jetty-ui`, `scripts/check.sh`; record counts.
- [ ] Structural check: `git grep -n 'handle_keys()\|pane_widgets(\|overview_keys()\|sync_preview_hold(' crates/jetty-ui/src/app/test_support.rs` prints nothing.
- [ ] Commit: `refactor(jetty-ui): the frame runs without eframe or a renderer, and the tests run it` (`Fixes #214`).

## Task 10: `conn.rs` becomes `conn/`

- **Issue:** #229 (the `Transport` split, in-band end states, test sleeps), #140 (`conn.rs`), #196 (sleep census).
- **Files:** Create `crates/jetty-ui/src/conn/mod.rs` (state, `Connection`, the loops), `conn/transport.rs`,
  `conn/server_process.rs`, `conn/connect.rs`, `conn/tests.rs`. Modify `crates/jetty-ui/src/app.rs` (`logic`'s
  close check), `app/session.rs`, `handoff.rs`, `lib.rs`; `tests/e2e`.
- **Requirement:**
  - A transport is two owned halves, one per thread; the two mutexes that guard nothing go. Stopping the server
    process is `server_process`'s, reached through the handle, not a transport method. The handshake is
    `jetty_protocol::handshake::client_handshake`; a copy plan 13 left here goes.
  - The end state is the incoming channel's last item: the app learns it while draining, after every earlier
    message. `Connection::state()` stays for callers that only ask.
  - No test sleeps to synchronise or to prove a negative, and none asserts on elapsed time. A wait is a receive
    with a deadline, or the scripted transport's gate. `retry_connect`'s backoff takes its sleep as an argument.
- **Interfaces:** `pub enum Incoming { Msg(ServerMsg), End(ConnState) }`;
  `Connection::try_iter(&self) -> impl Iterator<Item = Incoming>`; `End` is yielded once, last.
- **Tests** (in `conn/tests.rs`, on the scripted `Fake` and its `Gate` from today's `conn.rs` tests):
  - `the_end_state_follows_every_message_before_it`. Adversarial: `WindowClosed` straight after `OpenWindow`; a
    bad message after a good one; end of stream; a write error before `WindowClosed` (today's
    `write_error_does_not_preempt_window_closed`, kept).
  - Every existing test keeps its name and assertion with its wait replaced. The wall-clock assertions are
    restated on state: `send_does_not_block_on_a_slow_transport` (the send returns while the gate is shut),
    `stop_sends_term_then_kill`, `gives_up_when_the_server_never_appears` (counts tries through the injected sleep).
  - In `tests/e2e`, against the real server: `a_window_the_server_closes_handles_what_came_first`, which uses
    `ClientMsg::Sync` to know the server handled the request that closes the window. In
    `app/session_tests.rs`: `an_open_window_before_window_closed_is_carried_out` (the decision row).
- [ ] Write the new tests. Run `cargo test -p jetty-ui the_end_state_follows`; expect a compile failure.
- [ ] Three commits, the suite green at each (`Refs #229`, `Refs #140`, `Refs #196`): `refactor(jetty-ui): conn.rs
      is cut into state, transport, server process and connect`; `refactor(jetty-ui): a transport is two owned
      halves`; `fix(jetty-ui): a connection's end arrives after its last message`.
- [ ] Structural check: `git grep -n 'thread::sleep' crates/jetty-ui/src` shows only the backoff's production
      default; `git grep -n 'elapsed()' crates/jetty-ui/src/conn` prints nothing. Run `cargo test -p jetty-ui`,
      `cargo test -p jetty-e2e`, `scripts/check.sh`; record counts.

## Task 11: The dialogs file, and two test modules

- **Issue:** #231 (the `app/dialogs.rs` split, the galley cache, the missing view tests), #158, #187 (ui half).
- **Files:** Create `crates/jetty-ui/src/app/galley_cache.rs`, `app/consent_view.rs`, `crates/jetty-ui/src/reopen.rs`,
  `app/dialogs/tests.rs`, `app/windows/tests.rs`. Modify `app/dialogs.rs`, `app/activity_view.rs`,
  `app/windows.rs`, `app.rs`.
- **Requirement:** `app/dialogs.rs` holds the dispatcher only. The consent dialog's view state is in
  `consent_view.rs`. The pure reopen model (`Reopen`, `reopen_request`, `rerun_choice`, `rerun_dialog`,
  `missing_profile_notice`) is `reopen.rs`, and `Dialog::Rerun` becomes `Dialog::Reopen`, as on screen. One galley
  cache (`activity_view::LayoutCache`, moved to `galley_cache.rs`) serves the activity panel and the consent
  dialog, and reads the font atlas state each frame, as the panel's copy does. The Escape check exists once.
- **Tests:** moved unchanged: the tests of `app/dialogs.rs` (about 1200 lines) and of `app/windows.rs`. New, on
  Task 9's harness and the fixtures `consent_request`, `with_workspace` and `openers` of the dialogs tests:
  `a_consent_request_behind_another_dialog_opens_when_it_closes`; `closing_the_window_answers_not_now`;
  `a_consent_dialog_lays_out_again_after_the_font_atlas_changes` (if it passes before the change, #231's
  suspicion does not hold: record that). In `app/activity_view.rs`'s tests: `a_row_click_expands_its_output`,
  `the_close_button_closes_the_panel`, `a_running_entry_ticks_once_a_second`, `loading_and_cut_short_are_shown`.
  Adversarial: a request for the adapter already asked about; a click on a row scrolled out of view.
- [ ] Move the two test modules; `cargo test -p jetty-ui` counts are unchanged. Commit:
      `refactor(jetty-ui): the dialogs and windows tests move to their own files` (`Fixes #158`, `Refs #187`).
- [ ] Write the new tests; see each fail, or record that it passes. Cut the file; share the cache. Check:
      `wc -l crates/jetty-ui/src/app/dialogs.rs`; `git grep -n 'struct LayoutKey' crates/jetty-ui/src` shows one.
- [ ] Commit: `refactor(jetty-ui): dialogs.rs is the dispatcher; one galley cache; reopen is a pure module` (`Refs #231`).

## Task 12: The remaining shared fields

- **Issue:** #212 (done when no field is written from more than one file).
- **Files:** Modify `crates/jetty-ui/src/app.rs`, the `app/*.rs` files the ratchet still lists, `layering.rs`.
- **Requirement:** The allow-list is empty and deleted. Each field still on it gets the smaller of: a method in
  the one file that owns it, or a small type beside its glue (the pattern of `app/raise.rs` and `app/ime.rs`).
  Expected from the census at `0d7ac49b`: the window's life (`quitting`, `detached`, `restart_later`) as one
  type; the notice behind `show_notice`; the reported focus; `render_changes` behind marking methods;
  `preview_hold`, `overview_list` and `empty` each written from one file (plan 18 reshapes the Overview's state).
  `reset` is whole-type assignments and method calls; it names no field of a component.
- **Tests:** `no_app_field_is_assigned_from_two_files` with no allow-list; `reset_names_no_component_field` in
  `layering.rs` (no `self.a.b = ` in `reset`'s body; adversarial: a write through a local `let x = &mut self.a`).
- [ ] Empty the allow-list. Run `cargo test -p jetty-ui no_app_field`; expect it to list the fields left. Give each
      a home, one commit per group, the suite green at each. Record the field and `impl` counts and the gate's counts.
- [ ] Last commit: `refactor(jetty-ui): every ClientApp field has one writer` (`Fixes #212`).

## Task 13: Small types and names

- **Issue:** #229 (`Cell`), #231 (naming, status colours, `MAX_ENTRIES`), #219 (the two token waits).
- **Files:** Modify `crates/jetty-ui/src/input_router.rs`, `term_view.rs`, `select_mode.rs`, `search.rs`, `pointer.rs`,
  `status.rs`, `activity.rs`, `app/activity_view.rs`, `app/settings_view/draw.rs`, `app/raise.rs`, `app/windows.rs`, call sites.
- **Requirement:**
  - `Cell { row, col }` replaces every bare `(u16, u16)` cell; both `cell_at` functions return it and no caller
    swaps by hand (`pos_at(cell.1, cell.0)` goes).
  - Each status colour is one constant in `status.rs`, used by `activity_view.rs` and `settings_view/draw.rs`;
    `MAX_ENTRIES` comes from `jetty-core`. Select mode's types are `SelectMode`, `SelectInput`, `SelectOutcome`.
  - `LaunchQueue` and `RevealWait` share one token-wait machine; each difference Task 0 listed is kept with a
    comment or removed with a ledger ruling. If plan 14 has landed, New Window's token goes through its `launch`
    module; if plan 14 already merged the two, skip this bullet.
- **Tests:** a rename changes no test beyond the name; the token wait keeps the tests of `app/raise.rs` and
  `app/windows/tests.rs`. New: `every_status_has_one_colour` (`status.rs`); `a_cell_is_row_then_column_everywhere`
  (a mouse report and a select-mode move at one cell of a wide, short grid; `app/pointer_tests.rs`'s reporting fixture).
- [ ] Write the two tests; see the first fail to compile. One commit per bullet (`refactor(jetty-ui): …` with
      `Refs #229`, `Refs #231` or `Refs #219`); `cargo test -p jetty-ui` after each.
- [ ] Check: `git grep -n 'cell\.1, cell\.0' crates/jetty-ui/src` and `git grep -n 'from_rgb(0xb5' crates/jetty-ui/src/app` print nothing.

## Task 14: Exports and the module map

- **Issue:** #219 (`lib.rs` exports, the model and glue rule, the stale module lists).
- **Files:** Modify `crates/jetty-ui/src/lib.rs`, `app.rs` (module docs), `benches/grid_apply.rs` if a path moves.
- **Requirement:** A module is `pub` only if `apps/client`, `benches/` or `tests/e2e` names something in it
  (`git grep -n 'jetty_ui::' apps crates/jetty-ui/benches tests`). Code the dead-code lint then reports is
  deleted, or made `#[cfg(test)]` if only a test uses it (`consent::dialog_text`). `lib.rs`'s doc states the rule
  once: `src/x.rs` is a model, pure and tested alone; `src/app/x.rs` is its glue. The module lists in `lib.rs`
  and `app.rs` name every module that exists.
- **Tests:** `the_module_docs_name_every_module` in `layering.rs` (adversarial: a `#[cfg(test)]` module; a subfolder).
- [ ] Write the test; see it fail on the stale lists. Narrow the exports; follow the lint. Run `cargo test -p jetty-ui`,
      `cargo test -p jetty-e2e --no-run`, `scripts/check.sh`; record counts and the `pub mod` count (34 at `0d7ac49b`).
- [ ] Commit: `refactor(jetty-ui): lib.rs exports what the client, the bench and the e2e crate use` (`Refs #219`).

## Task 15: Close the plan

- [ ] `git tag backup/ui-app-split-pre-rebase HEAD`, then `git -c rerere.enabled=false rebase main`. Re-read every
      file both sides changed (`git diff --name-only <old-base>..main -- crates/jetty-ui apps/client tests/e2e`),
      `handle_keys`, `set_workspace` and `panes` first. Rebuild; run `scripts/check.sh`; record every count.
- [ ] Run the roadmap's "Done when" checks and record their output: `cargo test -p jetty-ui no_app_field` and
      `reset_names_no_component_field` (counts); the body of `reset`; Task 9's structural check; the field and
      `impl` counts beside Task 0's; `git grep -c 'thread::sleep' crates/jetty-ui` beside Task 0's census.
- [ ] Walk each bullet of #219, #229 and #231 against the tree. Comment on each shared issue with what is done
      (commit ids) and what is left, for whom: #219 (the token, plan 14; UI-thread spawns and `seqs`, plan 19), #229
      (plan 13, the keypad plan), #231 (plan 19; §1.1, plan 12), #196 (plan 12), #140 (`target.rs`), #187 (plan 15).
- [ ] File follow-up issues: pure models still under `app/` and the `*_view` names; each bug a pinned test
      exposed; each `perf` line for plan 19. List the issues this branch closes (#212, #213, #214, #158, #348; a
      shared issue only if its walk found nothing left). Report the ledger. Do not land.
- [ ] After the owner lands: `gh issue close <n> --comment "landed in <sha>"` for each, by hand.
