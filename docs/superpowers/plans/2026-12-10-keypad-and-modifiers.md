# Keypad Keys and the Full Modifier Set Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Keypad keys reach the engine as keypad keys, and Super, Hyper, Meta, Caps Lock and Num Lock reach it as
modifier bits, on Wayland; every other platform keeps today's behaviour behind the same trait.

**Architecture:**
- **The tap.** `jetty-platform` gains a `KeyTap` trait with neutral types (`KeypadKey`, `KeyMods`, `KeyRecord`) and
  a `NoKeyTap`. The window's existing Wayland session (today `Activator`, renamed `WaylandSession`) already owns a
  private `wl_keyboard`; it now also reads the keymap and the modifier events into an xkb state, and records each
  press and release whose keysym is a keypad keysym, with the modifiers and locks in effect.
- **xkb.** libxkbcommon is loaded at run time through `xkbcommon-dl`, already in `Cargo.lock` through winit. The
  FFI wrapper lives in `jetty-platform`, the one crate allowed `unsafe`.
- **Matching.** `jetty-ui`'s `KeyTagger` drains the records each frame and matches each keypad record to the egui
  key press it predicts (Kp4 predicts `Key::Num4`, KpLeft predicts `Key::ArrowLeft`). A matched press goes to the
  wire as the keypad key; anything unmatched goes as today. Repeats and releases take the name of their press.
- **Modifiers.** Shift, Alt and Ctrl stay egui's, per event. Super, Hyper, Meta, Caps Lock and Num Lock come from
  the tap: the record's own set for a keypad press, the set in effect at the frame for every other event.
- **Not changed:** the wire (it already carries every `Kp*` name and all eight kitty bits), `jetty-vt`,
  `jetty-term`, `jetty-server`, settings, shortcut matching.

**Tech Stack:** Rust 1.100, edition 2024; eframe/egui/egui-winit 0.38; winit 0.30; wayland-client 0.31;
xkbcommon-dl 0.4 (new direct dependency of `jetty-platform`, already locked).

**Spec:** issue #331 (`gh issue view 331`) and its bullet in #229. ADR draft:
`docs/adr/0033-a-key-tap-on-the-window-wayland-session.md` (number taken at landing). The issue wins where this plan
is silent.

## Owner decisions taken by this plan

| Decision | This plan's choice | Cost of choosing otherwise |
|---|---|---|
| How records meet egui's events | Records only for keypad keysyms. A press matches the first pending record whose predicted egui key equals the event's `key`; older records are dropped (egui never reported them). A record unmatched by the end of the frame after the one it was drained in is dropped. | Records for every key, aligned by scancode, give exact per-press modifiers but need a mirror of egui-winit's ~120-row physical key table (it drifts with each egui release) and a direct winit dependency in `jetty-ui`. |
| What a failed match does | The press goes exactly as today: main-row key, egui's three bits plus the frame's platform bits. | — (no other safe choice) |
| Modifier source | Shift, Alt, Ctrl from egui's event. Super, Hyper, Meta, Caps Lock, Num Lock: the keypad record's own set, else the tap's set at the frame. | Exact per-press bits for non-keypad keys need the full alignment above. Bound: a modifier or lock that changes between two presses inside one frame is reported at its frame state. |
| Where xkb comes from | `xkbcommon-dl` (MIT, dlopen, already locked through winit 0.30) as an optional dependency of `jetty-platform` under its Wayland feature; our own `unsafe` wrapper with `// SAFETY:` comments. | *Cheaper:* no xkb. Keypad from the evdev keypad block and Num Lock as real modifier Mod2, Super as Mod4; no Hyper or Meta; wrong on keymaps that move modifiers or keypad keysyms. *Other:* the `xkbcommon` crate (safe API) adds a crate to the lock and links libxkbcommon at build time. |
| Where the trait lives | `KeyTap` and its types in `jetty-platform` (`keys.rs`), conformance suite behind a `conformance` feature as in `jetty-core`. | In `jetty-core`'s ports: a new `jetty-platform` → `jetty-core` edge and keyboard types in the domain crate. |
| The Wayland session | Extend the existing session (owner's choice). `Activator` is renamed `WaylandSession`; it is created whenever the display is Wayland, with or without `xdg_activation_v1`; `can_activate()` replaces `is_some()` in `raise.rs`. Feature `wayland-activation` is renamed `wayland`. | Keeping the names leaves a type called `Activator` that taps keys and exists without activation. A second, independent session costs a roundtrip and a duplicate of the adoption code. |
| Super and Hyper on one modifier | Hyper is reported only when it maps to a real modifier Super does not; Meta only when it maps to one Alt does not. (Default xkeyboard-config maps Super and Hyper to Mod4, Meta and Alt to Mod1.) | Reporting both turns every Super chord into Super+Hyper for kitty programs. |
| Keypad keys egui reports as text only | KpMultiply (no egui `Key` exists for `*`) is matched to its `Text("*")`; holding it repeats; its release comes from its release record. | Leaving it as text: under DECKPAM and kitty flag 8 it sends `*`, and under flag 2 it never sends a release. |
| X11 | `NoKeyTap` now; a `feature` issue for an X11 tap (own x11rb connection, XI2 key events, xkbcommon-x11 state). | Implementing now: a second connection, XI2 selection and a socket pump, roughly the size of Task 3 again, tested only under Xvfb or Xwayland. |
| Windows and macOS | `NoKeyTap`; their taps belong to #21 and #22, the trait seam to #126. | — |
| The wire | No change: `PROTO_VERSION` and the golden bytes stay. v1 is a private rc, so a needed change would be one bump with no compatibility machinery. | — |
| The engine | Adds nothing. Its rule stays: under DECKPAM a keypad key sends `SS3` only while Num Lock is off (`legacy.rs`, test `keypad_keys`). So the visible DECKPAM change needs Num Lock off. | Changing the rule edits `jetty-vt` and its tests; out of this plan. |
| Shortcuts | Bindings keep matching egui's keys: Keypad Enter fires a binding on `enter`, as today. Keypad chords are not bindable. | Bindable keypad chords need a config schema change. |
| `mouse_mods` | Renamed `egui_mod_bits`: the kitty bits egui knows (Shift 1, Alt 2, Ctrl 4), used for mouse reports and as the base of key modifiers. | — |
| Commit trailers | `Refs #331` on every commit but the last, which carries `Fixes #331`; the rename also carries `Refs #229`. | — |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh keypad-mods`. Never commit on `main`. The executing session
  does not land; the owner lands with `scripts/land.sh`.
- TDD. Every new check is shown failing once before it is trusted. The gate is `scripts/check.sh`. Report counts
  ("Passed: N, Failed: 0"), never "tests pass".
- **Each task's last step** means: implement, re-run the task's tests and see them pass, run `cargo test -p <crate>`
  for each crate the task touched and record the counts, then commit with the message given.
- Conventional Commits scoped by crate. Stage by path. The commit adding `xkbcommon-dl` justifies it (why, size,
  maintenance), standards §2.
- Keep a ledger of rulings: each deviation from this plan, the reason, the cost if wrong. Report it at the end.
- Edit `crates/jetty-platform`, `crates/jetty-ui`, `Cargo.toml`, `docs/` only. `jetty-vt`, `jetty-term`,
  `jetty-server` and `jetty-protocol` are not edited. A task that seems to need one stops and records a ruling.
- `unsafe` only in `jetty-platform`, each block `#[allow(unsafe_code)]` with a `// SAFETY:` comment.
- No `#[cfg(target_os)]` or `#[cfg(feature)]` in `jetty-ui` logic: it sees only `KeyTap`.
- No per-frame allocation in the tap's drain or the tagger (reuse buffers); no file or socket work on the UI thread
  outside the Wayland dispatch that already runs there.
- Keysyms, key names and records are terminal input: log them at `trace` only (standards §1.5).
- Every size from the compositor is capped before use: `MAX_KEYMAP` = 1 MiB; `MAX_KEY_RECORDS` = 64.
- A test that needs libxkbcommon and cannot load it fails, naming the library (standards §3).
- Domain vocabulary (ADR-0006) in every name and string.

## Review Focus

1. **A keymap that changes or breaks mid-session.** A layout switch, an oversized or invalid keymap, a keymap event
   before any modifiers event: the tap turns off or follows the new keymap, never panics, and the client falls back
   to today's keys. *Pinned in Task 3.*
2. **Num Lock and Shift on the keypad.** Num Lock toggled between presses, Shift+keypad with Num Lock on: the key
   name and the Num Lock bit agree with the keysym at the press. *Pinned in Task 3.*
3. **Keys a mode or dialog takes.** The search bar, select mode, menu mode, a preedit, a dialog, the Overview: their
   presses still consume their records, so a later main-row press is never tagged as keypad. *Pinned in Task 5.*
4. **Focus moving with keys held.** Leave and enter, the keyboard moving to another terminal: no record from before
   reaches a later press, and no release goes to a terminal that did not get the press. *Pinned in Tasks 3 and 5.*
5. **A main-row twin and its keypad key in one frame.** The documented swap (the first egui press with the predicted
   key takes the record) happens only there, and both presses still type once. *Pinned in Task 4.*

## Out of scope

- An X11 tap (Task 7 files the issue); Windows and macOS taps (#21, #22); the `WaylandSession` trait seam (#126).
- Exact per-press Super, Hyper, Meta and lock bits for non-keypad keys (the alignment the decisions table rejects).
- `LeftHyper`, `RightHyper`, `LeftMeta`, `RightMeta` as key names: egui has no such keys; their bits are reported.
- The engine's Num Lock rule under DECKPAM; keypad chords in bindings.
- Keypad keysyms the engine has no name for (`KP_Space`, `KP_Tab`, `KP_F1` to `KP_F4`): they stay egui's keys.

---

### Task 0: Pre-flight

- [ ] Run `scripts/check.sh` before the first change. Record the counts. A failure here is not this plan's: stop.
- [ ] egui-winit 0.38 (`~/.cargo/registry/src/*/egui-winit-0.38.0/src/lib.rs`): read `on_keyboard_input`,
  `key_from_winit_key`, `key_from_named_key`, `key_from_key_code`. Confirm the location is dropped, `repeat` is left
  for egui to fill, and a key with neither logical nor physical egui key pushes no `Key` event.
- [ ] winit 0.30 (`src/platform_impl/linux/common/xkb/keymap.rs`, `keysym_to_key`): for each keypad keysym, note the
  logical key winit gives. With the egui-winit mapping, confirm every row of the predicted-key table in Task 4. A row
  that differs is corrected in Task 4 and recorded as a ruling.
- [ ] Confirm winit repeats keys on Wayland client-side (its seat keyboard repeat source): one `wl_keyboard.key`
  per press, however long it is held.
- [ ] `grep -n 'name = "xkbcommon-dl"' -A3 Cargo.lock`: confirm 0.4.x is locked and that its `src/lib.rs` binds
  `xkb_context_new`, `xkb_keymap_new_from_buffer`, `xkb_keymap_mod_get_index`, `xkb_state_new`,
  `xkb_state_update_mask`, `xkb_state_key_get_one_sym`, `xkb_state_mod_index_is_active` and the unref calls.
- [ ] Confirm the wire and server need nothing: `cargo test -p jetty-term -- mods_bits_match_kitty
  every_fixed_name_maps` and `cargo test -p jetty-vt -- keypad_keys lock_modifiers` pass; record the counts (a filter
  matching nothing exits 0: the count must be above 0).
- [ ] Read `pump_activator` (`app/raise.rs`) and where `handle_keys` runs (`app.rs`): records must be drained after
  the pump and before routing, in the same frame. Note the call order.
- [ ] Check #126 and plan 14 (`docs/superpowers/plans/`): if `Activator` already sits behind a trait, adapt Task 2
  to it and record a ruling.
- [ ] Where a claim no longer holds, record a ruling and adapt or drop the task.

### Task 1: The `KeyTap` port and its neutral types

- **Files:** Create `crates/jetty-platform/src/keys.rs`, `crates/jetty-platform/src/keys/conformance.rs`. Modify
  `crates/jetty-platform/src/lib.rs` (exports, a `conformance` module), `crates/jetty-platform/Cargo.toml` (feature
  `conformance = []`).
- **Requirement:** The types say what the platform knows about keys and nothing about egui, the wire or the engine.
  `KeyTap`'s rustdoc states its contract: `drain` appends records in arrival order and never blocks or touches the
  OS; a second `drain` with nothing new appends nothing; `mods_now` is `None` while the platform cannot tell;
  neither requires `Send`.
- **Interfaces (Produces):**
  - `pub struct KeyMods(u8)` with `SHIFT = 1, ALT = 2, CTRL = 4, SUPER = 8, HYPER = 16, META = 32, CAPS_LOCK = 64,
    NUM_LOCK = 128` (kitty's values), `const fn bits(self) -> u8`, `const fn union(self, Self) -> Self`,
    `const fn contains(self, Self) -> bool`, `const EMPTY`.
  - `pub enum KeypadKey` with the 29 keys the wire names `Kp*`: `Kp0`..`Kp9`, `Decimal`, `Divide`, `Multiply`,
    `Subtract`, `Add`, `Enter`, `Equal`, `Separator`, `Left`, `Right`, `Up`, `Down`, `PageUp`, `PageDown`, `Home`,
    `End`, `Insert`, `Delete`, `Begin`; `pub const ALL: [KeypadKey; 29]`.
  - `pub enum KeyAction { Press, Release }`.
  - `pub struct KeyRecord { pub key: KeypadKey, pub action: KeyAction, pub code: u32, pub mods: KeyMods }`; `code`
    is an opaque platform key code that pairs a release with its press.
  - `pub trait KeyTap { fn drain(&mut self, out: &mut Vec<KeyRecord>); fn mods_now(&self) -> Option<KeyMods>; }`
  - `pub struct NoKeyTap;` (drains nothing; `mods_now` is `None`). `pub const MAX_KEY_RECORDS: usize = 64`.
  - `jetty_platform::conformance::key_tap_conformance<T: KeyTap>(primed: T, expected: &[KeyRecord])`: `primed`
    holds exactly `expected`; checks order, append-not-clear, a second drain empty, `mods_now` unchanged by a drain.
- **Tests** (in `keys.rs`):
  - `key_mods_use_the_kitty_bit_values`: each constant against the numbers above; `union` and `contains`.
  - `keypad_keys_are_29_and_distinct`.
  - `no_key_tap_conforms`: `key_tap_conformance(NoKeyTap, &[])`, and `mods_now() == None`.
  - `the_suite_rejects_a_tap_that_clears_out`: a tap that clears `out` before appending fails the suite
    (`std::panic::catch_unwind`). Adversarial: a tap that returns records twice; one that reverses them.
- [ ] Write the tests. Run `cargo test -p jetty-platform keys::`: expect a compile failure naming `KeyMods`.
- [ ] Implement the types and a stub suite that accepts everything: `the_suite_rejects_a_tap_that_clears_out`
  fails against the stub. Then implement the suite.
- [ ] Verify and commit `feat(jetty-platform): a key tap port for what the toolkit drops` (`Refs #331`).

### Task 2: The window's Wayland session, split and renamed

- **Files:** Move `crates/jetty-platform/src/activation.rs` to `crates/jetty-platform/src/wayland/mod.rs`
  (`WaylandSession`, adoption, `proof`, `pump`, `close`), `wayland/activation.rs` (token request, poll, activate,
  `check_token`, the xdg dispatch), `wayland/seat.rs` (seats, the registry, seat, keyboard and pointer dispatch,
  `SerialTracker`). Modify `crates/jetty-platform/src/lib.rs`, `crates/jetty-platform/Cargo.toml` (feature
  `wayland`), `crates/jetty-ui/Cargo.toml`, `crates/jetty-ui/src/app/raise.rs`.
- **Requirement:** No behaviour change except two. `WaylandSession::new` returns a session whenever both handles
  are Wayland, whether or not the compositor offers `xdg_activation_v1`. `can_activate()` says whether it does;
  without it `request_token` does nothing, `poll_token` is `None` and `activate` returns `PlatformError::Wayland`.
  `raise.rs` passes `can_activate()` where it passed `activator.is_some()`. Every existing test keeps its name and
  passes. The module docs and the `lib.rs` crate doc say the session is the window's Wayland connection with two
  capabilities, activation and (Task 3) the key tap.
- **Interfaces (Produces):** `jetty_platform::WaylandSession` (feature `wayland`) with `new`, `pump`,
  `request_token`, `poll_token`, `activate`, `close` as `Activator` had them, and `can_activate(&self) -> bool`.
- **Tests:** the moved tests (`non_wayland_handles_give_none`, `only_a_wayland_pair_is_adopted`,
  `only_the_adopted_display_is_live`, `check_token_applies_the_protocol_rule`, `serial_tracker_keeps_latest`) and
  `raise.rs`'s `raise_plan` tests, unchanged. Record `cargo test -p jetty-platform --features wayland` and
  `cargo test -p jetty-ui raise` counts before the move and after: they must be equal.
  - The session without activation needs a live compositor: NOT MEASURED in tests; Task 7's owner check covers a
    session with activation only.
- [ ] Record the counts. Move and rename; build; run the counts again.
- [ ] Verify and commit `refactor(jetty-platform): the window's Wayland session, split by capability`
  (`Refs #331`).

### Task 3: The Wayland key tap

- **Files:** Create `crates/jetty-platform/src/xkb.rs` (the FFI wrapper), `crates/jetty-platform/src/wayland/keys.rs`
  (`KeyTracker`), `crates/jetty-platform/testdata/keymap-shared.xkb`, `crates/jetty-platform/testdata/keymap-own.xkb`.
  Modify `wayland/seat.rs` (keyboard dispatch), `wayland/mod.rs` (`keys()`), `crates/jetty-platform/Cargo.toml` and
  the root `Cargo.toml` (`xkbcommon-dl` under `[workspace.dependencies]`, optional in `jetty-platform`, enabled by
  `wayland`).
- **Requirement:**
  - **Keymap.** On `wl_keyboard.keymap` with format `xkb_v1` and `size` at most `MAX_KEYMAP`, read `size` bytes
    from offset 0 with positioned reads (`std::os::unix::fs::FileExt::read_exact_at`), never `read`: the file
    description may be shared with the compositor and other clients. Strip the trailing NUL; compile with a context
    that reads no environment and no include paths. Any failure (library missing, too large, no keymap, compile
    error) turns that keyboard's tap off and logs one `warn`; a later valid keymap turns it on again.
  - **State.** `wl_keyboard.modifiers` updates the state (`update_mask(depressed, latched, locked, 0, 0, group)`).
  - **Records.** On `wl_keyboard.key` while the keyboard focuses our surface and its keymap is compiled: the keysym
    at the current state for `key + 8`; a keypad keysym (`KP_0`..`KP_9`, `KP_Decimal`, `KP_Divide`,
    `KP_Multiply`, `KP_Subtract`, `KP_Add`, `KP_Enter`, `KP_Equal`, `KP_Separator`, `KP_Left`, `KP_Right`,
    `KP_Up`, `KP_Down`, `KP_Prior`/`KP_Page_Up`, `KP_Next`/`KP_Page_Down`, `KP_Home`, `KP_End`, `KP_Insert`,
    `KP_Delete`, `KP_Begin`) pushes a `KeyRecord` with `action` from the key's state, `code = key` and the current
    `KeyMods`. The queue holds
    `MAX_KEY_RECORDS` and drops its oldest.
  - **Mods.** All eight bits from the effective state. Find the real modifiers that Alt, Meta, Super, Hyper and
    NumLock map to, once per keymap, with a scratch state (`update_mask` with the virtual modifier's bit, then read
    which of the eight real modifiers are active); if the pinned libxkbcommon does not resolve a virtual bit that
    way, stop and record a ruling. Apply the Hyper and Meta rule of the decisions table. `CAPS_LOCK` is `Lock`
    active; `NUM_LOCK` is NumLock's real modifier active.
  - **Seats.** `KeyTaps` holds one `KeyTracker` per keyboard (keyed by seat), one record queue for all, and
    implements `KeyTap`. `mods_now` is the set of the keyboard that last sent a key or modifiers event while
    focusing our surface; `None` when no keyboard focuses our surface or that keyboard's tap is off.
  - **Session.** `WaylandSession::keys(&mut self) -> &mut dyn KeyTap` (the session's `KeyTaps`). `drain` touches
    no Wayland object, so it needs no display proof. `SEAT_VERSION` stays 5 (no compositor-side repeats arrive).
  - **Fixtures**, hand-written, self-contained (no `include`): `keymap-shared.xkb` with Shift, Caps Lock, Control,
    Alt, Super, Hyper, Meta, Num Lock, the main-row `4`, `a`, the keypad `4`, `5`, `+`, `*`, Enter and the keypad
    decimal key, a `KEYPAD` type on Num Lock, Super and Hyper on Mod4, Alt and Meta on Mod1, Num Lock on Mod2;
    `keymap-own.xkb` the same with Hyper on Mod3 and Meta on Mod5.
- **Tests** (`xkb.rs`, `wayland/keys.rs`; `KeyTracker` takes the events as calls: `keymap(bytes)`,
  `modifiers(d, l, lk, group)`, `enter()`, `leave()`, `key(code, pressed)`):
  - `virtual_modifiers_resolve_to_real_ones`: shared fixture: Super and Hyper to Mod4, Meta and Alt to Mod1, NumLock
    to Mod2.
  - `keypad_four_with_num_lock_is_kp4_with_the_num_lock_bit`, `keypad_four_without_num_lock_is_kp_left`,
    `shift_keypad_four_with_num_lock_is_kp_left`, `a_main_row_key_makes_no_record`.
  - `super_held_sets_super_not_hyper_when_they_share_mod4`, `hyper_has_its_own_bit_on_its_own_modifier` (own
    fixture), `meta_sharing_alt_is_not_reported`, `caps_lock_on_sets_the_caps_lock_bit`.
  - `keys_outside_our_focus_make_no_record`: before `enter`, after `leave`.
  - `a_new_keymap_replaces_the_old`: shared then own fixture; Hyper's bit follows.
  - `a_bad_keymap_turns_the_tap_off_until_a_good_one`: oversized, not text, empty; then the shared fixture.
    Adversarial: a keymap event before any modifiers event; a key event with no keymap yet.
  - `the_keymap_is_read_without_moving_the_file_offset`: a temp file with its offset at 5 reads whole and keeps 5.
  - `the_record_queue_keeps_the_newest`: 65 presses keep the last 64.
  - `the_mods_are_the_last_typing_keyboards`: `KeyTaps` with two keyboards; adversarial: the last one leaves.
  - `key_taps_conform`: the suite with two primed records.
  - The library missing at run time: NOT MEASURED (the gate machine has it); the code path is the same turn-off.
- [ ] Write the fixtures and the tests. Run `cargo test -p jetty-platform --features wayland keys`: expect a compile
  failure naming `KeyTracker`. First run `virtual_modifiers_resolve_to_real_ones` alone against the wrapper.
- [ ] Implement the wrapper (raw pointers keep it `!Send`; unref on drop), the tracker, the dispatch, `keys()`.
- [ ] Verify; run `cargo deny --locked check` (record its result) and commit
  `feat(jetty-platform): the Wayland session taps keypad keys and modifiers through xkb` (`Refs #331`; the
  dependency's justification in the body).

### Task 4: `KeyTagger` matches keypad records to egui presses

- **Files:** Create `crates/jetty-ui/src/key_tags.rs`. Modify `crates/jetty-ui/src/lib.rs` (module),
  `crates/jetty-ui/src/input.rs` (`keypad_name`), `crates/jetty-ui/src/app.rs` (fields, `key_tap`),
  `crates/jetty-ui/Cargo.toml` (`jetty-platform` with feature `conformance` in dev-dependencies),
  `crates/jetty-ui/src/app/raise.rs`, `crates/jetty-ui/src/app/keys.rs`.
- **Requirement:**
  - `KeyTagger` is pure, with no egui context. `begin_frame` drains the tap into a reused buffer, files press
    records as pending with the frame's number, drops pending records drained two frames ago, and keeps `mods_now`.
    `tag` for a `Key` press with `repeat: false` returns the first pending record whose predicted key equals the
    event's `key`, and drops every pending record before it; for any other event it returns `None` and consumes
    nothing. `forget` drops everything pending.
  - The app's plumbing lands here, so the tagger is used (the dead-code lint): `ClientApp::key_tap(&mut self) ->
    &mut dyn KeyTap` is the Wayland session's tap when there is a session, else the injected tap
    (`ClientApp::set_key_tap(Box<dyn KeyTap>)`, default `NoKeyTap`). `handle_keys` calls `begin_frame` once, then
    passes every event of the frame through `tag` exactly once, before the search bar, select mode, menu mode, the
    input method and resize mode see it, and on the paths where a dialog or the Overview takes the frame. Window
    focus loss calls `forget`. Task 5 uses the tags; until then they are dropped.
  - The predicted-key table (corrected by Task 0's findings):

  | Keypad keys | egui `key` |
  |---|---|
  | `Kp0`..`Kp9` | `Num0`..`Num9` |
  | `Decimal`, `Divide`, `Subtract`, `Add`, `Enter`, `Equal`, `Separator` | `Period`, `Slash`, `Minus`, `Plus`, `Enter`, `Equals`, `Comma` |
  | `Left`, `Right`, `Up`, `Down` | `ArrowLeft`, `ArrowRight`, `ArrowUp`, `ArrowDown` |
  | `PageUp`, `PageDown`, `Home`, `End`, `Insert`, `Delete` | the same names |
  | `Begin` | `Num5` (no logical key: egui uses the physical key) |
  | `Multiply` | none: text only (Task 6) |
- **Interfaces (Produces):** `pub(crate) struct KeyTagger`; `fn begin_frame(&mut self, tap: &mut dyn KeyTap)`;
  `fn tag(&mut self, ev: &egui::Event) -> Option<KeypadTag>`; `fn mods_now(&self) -> Option<KeyMods>`;
  `fn forget(&mut self)`; `pub(crate) struct KeypadTag { pub key: KeypadKey, pub mods: KeyMods }`;
  `fn predicted_key(k: KeypadKey) -> Option<egui::Key>`. In `input.rs`: `pub fn keypad_name(k: KeypadKey) -> KeyName`.
- **Tests** (`key_tags.rs`; the task adds `#[cfg(test)] pub(crate) struct FakeTap`, records and `mods_now` the
  test sets through a shared handle between frames, and runs `key_tap_conformance` on it):
  - `every_keypad_key_predicts_the_key_egui_sends`: all 29 rows of the table.
  - `every_keypad_key_has_its_own_wire_name` (`input.rs`): 29 distinct `KeyName::Kp*`.
  - `a_keypad_record_tags_the_press_it_predicts`; `num_lock_off_keypad_four_tags_the_arrow`.
  - `a_press_with_no_record_is_untagged`.
  - `a_record_egui_never_reported_is_dropped_by_a_later_match`: records KpEnter, Kp4; events `Num4` → Kp4; then
    `Enter` is untagged.
  - `a_record_matched_in_the_next_frame_tags_its_press`; `a_record_two_frames_old_is_dropped`.
  - `repeats_releases_and_text_consume_no_record`; `forget_drops_every_pending_record`.
  - `a_main_row_twin_before_its_keypad_press_takes_the_tag` (pins the documented swap). Adversarial: two keypad
    presses of one key in a frame; a release record (never pending); 65 records in one drain.
- [ ] Write the tests. Run `cargo test -p jetty-ui key_tags`: expect a compile failure naming `KeyTagger`.
- [ ] Implement the tagger, then the plumbing. Run `cargo clippy -p jetty-ui -- -D warnings`: no dead code.
- [ ] Verify and commit `feat(jetty-ui): keypad records are matched to egui's key presses` (`Refs #331`).

### Task 5: Keypad keys reach the terminal

- **Files:** Modify `crates/jetty-ui/src/input_router.rs`, `crates/jetty-ui/src/app/keys.rs`,
  `crates/jetty-ui/src/app/test_support.rs` (injects Task 4's `FakeTap`). Test: router tests in
  `input_router.rs`; app tests in a new `crates/jetty-ui/src/app/keypad_tests.rs`.
- **Interfaces (Consumes):** Task 4's `KeyTagger`, `KeypadTag`, `keypad_name`, `FakeTap`, `ClientApp::set_key_tap`.
- **Requirement:**
  - `KeyRouter::route` takes the event's `Option<KeypadTag>`. A tagged press goes as `KeyCode::Named(keypad_name)`,
    with its text (Kp4's `4` still waits for its `Text`). A repeat of a press the router sent as a keypad key
    repeats as that key; its release already names the press's key.
  - Shortcuts match egui's key as today.
- **Tests:** the app with one terminal and `key_frame`, `take_sent` (`app/test_support.rs`), as the key-frame tests in
  `app/ime_tests.rs` build it; a `FakeTap` injected with `set_key_tap`.
  - `a_keypad_press_reaches_the_terminal_as_a_keypad_key`: record Kp5, events `Key{Num5}`, `Text("5")` →
    `ClientMsg::Key` with `KeyName::Kp5`, text `5`.
  - `without_a_tap_a_keypad_press_is_the_main_row_key`: no records → `KeyCode::Char('5')` (today's).
  - `a_keypad_repeat_and_release_name_the_keypad_key`.
  - `keypad_enter_still_fires_a_binding_on_enter`.
  - `keys_a_mode_takes_still_consume_their_records`: the search bar open takes a keypad `4`; after it closes, a
    main-row `4` in the next frame is `Char('4')`. Adversarial: select mode, menu mode, a preedit, a dialog, the
    Overview; the window losing focus between the frames.
  - `a_keypad_release_after_the_keyboard_moves_reaches_no_terminal`.
- [ ] Write the tests. Run `cargo test -p jetty-ui keypad`: expect `Char('5')` where `Kp5` is asserted.
- [ ] Implement.
- [ ] Verify and commit `feat(jetty-ui): keypad keys reach the terminal as keypad keys` (`Refs #331`).

### Task 6: Super, Hyper, Meta and the locks; the text-only keypad key

- **Files:** Modify `crates/jetty-ui/src/input.rs`, `crates/jetty-ui/src/input_router.rs`,
  `crates/jetty-ui/src/app/pointer.rs`, `crates/jetty-ui/src/key_tags.rs`, `crates/jetty-ui/src/app/keys.rs`.
  Test: `input.rs`, `key_tags.rs`, `app/keypad_tests.rs`, `app/pointer_tests.rs`.
- **Requirement:**
  - `mouse_mods` becomes `egui_mod_bits` at every call site, its doc saying what it is. Mouse reports carry only
    those bits.
  - A key event's `mods` is `egui_mod_bits(event modifiers)` with Super, Hyper, Meta, Caps Lock and Num Lock added:
    the tag's set for a tagged press, else `mods_now()` (nothing added when it is `None`). Repeats and releases use
    `mods_now()`.
  - KpMultiply: `KeyTagger::tag_text(&mut self, text: &str) -> Option<TextKeypad>` for a `Text` the router would
    send as bare text. A pending text-only record whose text (`*`) equals it makes a `Press`; while that key is held
    (its press matched, its release record not yet drained) the same text makes a `Repeat`. Its release record
    (paired by `code`) is handed out by `KeyTagger::take_releases(&mut self, out: &mut Vec<KeypadKey>)`, which
    `KeyRouter::finish_frame` calls; the router sends the release only if it sent the press.
    `pub(crate) struct TextKeypad { pub key: KeypadKey, pub kind: KeyKind, pub mods: KeyMods }`.
- **Tests:**
  - `a_key_with_super_held_carries_the_super_bit` (`mods_now` SUPER, event `Key{A}`, `Text("a")` → mods 8).
  - `caps_lock_on_sets_bit_64`, `num_lock_on_sets_bit_128_on_a_keypad_digit` (the tag's set, not `mods_now`'s).
  - `without_a_tap_the_mods_are_egui_bits_only`; `a_release_carries_the_mods_of_its_frame`.
  - `mouse_reports_carry_no_platform_bits` (`app/pointer_tests.rs`, a reporting terminal with `mods_now` SUPER).
  - `keypad_multiply_types_as_a_keypad_key`, `holding_keypad_multiply_repeats_it`,
    `keypad_multiply_release_is_sent_once`. Adversarial: Shift+8 (`Key{Num8}`, `Text("*")`) with no record stays
    `Char('8')` with text `*`; an input-method commit `*` with no record stays text; a two-frame-old record; a
    release record whose press was a shortcut's.
- [ ] Rename first (no test changes but the name); build. Write the tests. Run `cargo test -p jetty-ui -- super_bit
  multiply`: expect mods 0 and a `Routed::Text("*")`.
- [ ] Implement.
- [ ] Verify and commit `feat(jetty-ui): Super, Hyper, Meta and the locks reach the terminal` (`Refs #331`,
  `Refs #229`).

### Task 7: Close the plan

- **Files:** Modify `docs/user/keyboard.md` (a short "Keypad and modifier keys" section: what reaches programs on
  Wayland, the Num Lock rule under DECKPAM, X11 not yet with the issue number), `docs/engineering/standards.md` §1.2
  (the platform line: "Wayland session: activation and the key tap (feature `wayland`)").
- [ ] File a `feature` issue: "The X11 client produces no keypad keys, Super, Hyper, Meta or lock bits": an X11
  `KeyTap` on its own x11rb connection, XI2 key events on the window, xkbcommon-x11 keymap and state; links #331.
- [ ] File a `perf` issue: the keymap is compiled on the UI thread at each keymap event (window start, layout
  switch): NOT MEASURED.
- [ ] Comment on #126: `WaylandSession` now carries the key tap; its trait seam should cover both capabilities.
  Comment on #229: the keypad bullet and the `mouse_mods` rename are done (sha).
- [ ] Rebase onto `main` before this task (`docs/rules/process/specs-and-plans.md`); look for plans that touched
  `input_router.rs`, `app/keys.rs` or `jetty-platform`. Run `scripts/check.sh`; record every count.
- [ ] Hand the owner the manual check (a sandboxed client, `XDG_RUNTIME_DIR`, `XDG_STATE_HOME`, `XDG_CONFIG_HOME` in
  temp folders, `WAYLAND_DISPLAY` absolute): with Num Lock off, `printf '\e='; cat -v` then keypad 5 shows `^[Ou`;
  `printf '\e[>8u'; cat -v` then keypad 5 with Num Lock on shows `^[[57404;129u`; `printf '\e[>1u'; cat -v` then
  Super+A (if the compositor passes it) shows `^[[97;9u`; Caps Lock on adds 64 under flag 8.
- [ ] Set the ADR's status line as the owner rules. Report the ledger of rulings and the counts. Commit
  `docs: keypad keys and modifiers are documented` (`Fixes #331`).
