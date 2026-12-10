# Tray and D-Bus Review Fixes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make the tray helper follow its surroundings (the session bus, the notification server, the settings),
give every tray menu item a stable id, serve an attention icon, and put the tray's vocabulary in `jetty-tray`.

**Architecture:**
- **Lifecycle.** `jetty_dbus::Connection` reports its end. The helper ends unsuccessfully on it, and when it refuses a
  server message, so the server's existing restart rule (ADR-0026) brings it back. `jetty-server` does not change.
- **Notifications.** The policy sees every view whether or not a notification client runs. A change of the
  notification server's owner is an event: the helper forgets the old server's ids and asks for capabilities again.
- **Menu and item.** Submenus and separators carry the caller's id, as actions do. The item serves the attention
  icon properties with the normal icon. `Value::Bytes` carries `ay`.
- **Seam.** The tray's model and event types move into `jetty-tray`, beside the ports. `jetty-dbus` takes the app
  identity and labels as inputs. `crates/jetty-tray/src/dbus.rs` is the one place that converts.
- **Not changed:** the Jetty wire protocol, `crates/jetty-server/src`, the `#[cfg(unix)]` gating, the standards.

**Tech Stack:** Rust 1.100, edition 2024; crossbeam-channel 0.5; thiserror; tracing. No new dependency.

**Spec:** issues #232, #233, #234, #235, #236 (read each with `gh issue view <n>`; the issue wins where this plan is
silent). Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`. **Binding:**
`docs/engineering/standards.md`, ADR-0011 (threads, no async), ADR-0021 (tray, notifications), ADR-0026 (restarts).

## Owner decisions taken by this plan

| Decision | This plan's choice | Cost of choosing otherwise |
|---|---|---|
| Ids of submenus and separators (#232) | The caller supplies a stable id for every item; one id space, unique across kinds. | Generated ids never reused for another kind: no API change, but `jetty-dbus` remembers every id it gave out. |
| The bus connection ends (#233) | The helper exits non-zero; the server restarts it within ADR-0026's budget (3 per 10 minutes). | Reconnecting in place keeps the process, but the item, the menu, the subscriptions and the ids on screen are all rebuilt in-process: more states to test. |
| The helper refuses a server message (#236) | It exits non-zero. A server that always sends the bad message uses up the budget, then the tray stays off. | Exit 0 (today): no restart until the next window attaches. |
| Attention icon (#234) | Serve the attention properties with the normal icon; `Status` stays `NeedsAttention`. | `Status` always `Active`: simpler, but Plasma no longer brings a hidden item forward. |
| Byte arrays (#236) | `Value::Bytes(Vec<u8>)`; an `ay` always decodes to it and counts as one value. Caps keep their values. | Leave it to plan 19: the attention pixmap doubles the item's value count meanwhile. |
| Where the tray's types live (#235) | In `jetty-tray`; `jetty-dbus` holds no product string. | A Windows or macOS tray (#21, #22) starts by moving types. |
| Characters removed from labels and bodies (#236) | Bidi controls and zero-width characters go, ZWJ and ZWNJ included; line separators become spaces. | Keeping ZWJ and ZWNJ keeps emoji sequences whole and leaves invisible characters in titles. |
| Shipping-configuration clippy (#235) | Added to `scripts/check.sh` only if plan 01 added none (Task 0 checks). | The same check twice. |
| A stale `DBUS_SESSION_BUS_ADDRESS` (#236) | Not fixed here; the closing task files an issue. A restarted helper that finds no bus still says goodbye. | The fix sends the attaching window's bus address to the server: a wire change. |

## Global Constraints

- Execute in its own worktree (`scripts/new-worktree.sh fix-tray-dbus`). Never commit on `main`. The executing
  session does not land: the owner lands with `scripts/land.sh`.
- TDD: show every new check failing once before trusting it. The gate is `scripts/check.sh`; report counts
  ("Passed: N, Failed: 0"), never "tests pass".
- Conventional Commits scoped by crate. Stage by path. Each fixing commit says `Fixes #<n>` (`Refs #236` for one
  bullet of #236; the last one says `Fixes #236`).
- Keep a ledger of rulings (each deviation from this plan, the reason, the cost if wrong) and report it at the end.
- No wire change: do not edit `crates/jetty-protocol`. In `crates/jetty-server`, add one new test file and touch
  nothing else (plan 08 edits the crate at the same time).
- `jetty-dbus` depends on no Jetty crate and keeps `#![forbid(unsafe_code)]`. `thiserror` in both libraries,
  `anyhow` only in `apps/tray`, no `unwrap`/`expect` outside tests. Bus calls stay on the worker threads: nothing
  blocks the service loop.
- New tests wait on channels with the file's `WAIT`; they never sleep or spin. They use the fake bus
  (`jetty_dbus::testing::FakeBus`) only: nothing registers on the real session bus.
- An ADR that records a changed rule is amended in the task that changes it, with a dated note in its status line.
- The owner-run checks (Tasks 4 and 5) need a real tray host: the executing session lists them in its report and
  does not run them.

## Review Focus

1. **A restart that never comes.** A helper that ends because the bus ended must not say goodbye first: a `Detach`
   stops every later restart. *Pinned in Task 1* (`a_lost_bus_ends_the_loop_without_a_goodbye`).
2. **Replay after notifications are switched back on.** Changes made while they were off must show nothing later,
   and a show in flight at the switch must not doom the terminal's next notification. *Pinned in Task 2.*
3. **An id from the old notification server.** After the server restarts, a click or a look that carries an old id
   must reveal nothing and close nothing. *Pinned in Task 3.*
4. **An id that changes kind.** Adding or removing a workspace, pausing, resuming, and the "More in the Overview…"
   entry must never give one id two kinds. *Pinned in Task 4* (`no_id_changes_kind_when_the_menu_changes`).
5. **A hung notification server at exit.** Closing what is on screen must never hold the helper's exit past its
   deadline. *Pinned in Task 7.*

## Out of scope

- The standards' wording about `jetty-dbus` ("no OS code"): plan 12 (`review-docs`).
- One shared temp-file-and-rename writer (#189): plan 14 (`platform-seam`). `Hints` keeps its own until then.
- Consistent `#[cfg(unix)]` gating and a tray off Linux (#21, #22): no plan of this round.
- Measuring allocation per tray update: plan 19 (`perf-review`). Task 8 makes no performance claim.
- The server's restart logic (`crates/jetty-server/src/helper.rs`): unchanged; plan 08 (`fix-server`) owns the crate.
- Whether the protocol refuses an empty activation token (#125): plan 13 (`wire-boundary`).
- A fake bus that applies match rules or checks the uid: Task 12 runs the real-daemon suite in the release gate instead.
- #236's "Tracker" bullet: the closing task comments on #119 and #120; Task 2 fixes ADR-0021's stale sentence.

---

### Task 0: Pre-flight

- [ ] Record `git rev-parse HEAD`. Run `scripts/check.sh` and record the counts before the first change.
- [ ] Confirm each claim below still holds. Where one does not, record a ruling and drop or shrink its task.
  - #232: `grep -n "next_generated" crates/jetty-dbus/src/dbusmenu.rs` still shows generated ids.
  - #233: `grep -n "pub fn" crates/jetty-dbus/src/conn.rs` shows no way to learn that the connection ended;
    `grep -n "self.notes.is_some()" crates/jetty-tray/src/service.rs` shows the policy skipped in `server`;
    `grep -n "name_owner_changes" crates/jetty-dbus/src/notifications.rs` prints nothing.
  - #234: `grep -n "Attention" crates/jetty-dbus/src/sni/objects.rs` shows only the status string.
  - #235: `grep -n "jetty_dbus" crates/jetty-tray/src/ports.rs crates/jetty-tray/src/menu.rs` prints lines.
  - #236: read each bullet against the file it names.
- [ ] `grep -n "clippy" scripts/check.sh`: if a line already lints `jetty-dbus` and `jetty-tray-app` without
  `--all-targets`, drop the clippy half of Task 12 (a ruling).
- [ ] `grep -n "AttachTo::Tray" crates/jetty-server/tests/*.rs crates/jetty-server/tests/common/mod.rs`: note what
  the server's tests already check about a tray attach. Task 10 adds only what is missing.

### Task 1: The helper ends unsuccessfully when the bus ends or it refuses a server message

- **Issue:** #233 (edge 1); #236 (first question).
- **Files:** Modify `crates/jetty-dbus/src/conn.rs`, `crates/jetty-dbus/src/conn/shared.rs`,
  `crates/jetty-tray/src/{service,conn,lib}.rs`, `apps/tray/src/main.rs`,
  `docs/adr/0026-tray-helper-follows-its-process.md`. Test: `crates/jetty-dbus/tests/fake_bus.rs`,
  `crates/jetty-tray/src/service/tests.rs`, `crates/jetty-tray/src/conn/tests.rs`, `apps/tray/src/main.rs` (`tests`).
- **Requirement:** When the session bus connection ends for any reason, the helper exits non-zero and sends no
  `Detach`. When its reader refuses a server message (it fails validation or does not decode), the helper exits
  non-zero. A server that hangs up, `WindowClosed` and a goodbye still exit 0.
- **Tests:**
  - `closed_reports_the_end_of_the_connection` (`tests/fake_bus.rs`). State: a connection whose bus goes away;
    `bus_going_away_fails_pending_calls` builds it. Adversarial: a receiver taken after the end; an explicit
    `Connection::close`; an end by a bad frame (`a_frame_that_cannot_be_resynchronised_ends_the_connection`).
  - `a_lost_bus_ends_the_loop_without_a_goodbye` (`service/tests.rs`). State: a running service; `start(Options)`
    builds it. The task adds the bus-closed sender to `Harness` and makes `Harness::ended` return why the loop
    ended. Adversarial: server messages queued when the bus goes; the bus and the server gone together.
  - `a_refused_server_message_is_told_apart_from_a_hang_up` (`conn/tests.rs`). State: a scripted server socket;
    `fake_server` answers the handshake once, and the task lets it send one more message. Adversarial: a clean
    end of stream; a socket error mid-frame; bytes that do not decode.
  - `exit_code_follows_why_the_helper_ended` (`apps/tray`): every pair of loop end and reader end.
- **Interfaces:** `Connection::closed(&self) -> Receiver<()>` closes and never receives (as
  `TrayConnection::flushed`). `Inputs::bus_closed: Receiver<()>`. `TrayService::run` returns `jetty_tray::Ended`
  (`ServerGone`, `ServerClosed`, `Goodbye`, `BusLost`). `TrayConnection::read_end: Receiver<ReadEnd>` (`Closed`,
  `Refused`), sent before `incoming` closes.
- [ ] Read `validate_server_msg` (`crates/jetty-protocol/src/caps.rs`) for a message it refuses, and whether
  `FrameReader::read_msg` tells a decode failure from an I/O error. If not, only a validation failure is a refusal.
- [ ] Write the tests. `cargo test -p jetty-dbus --test fake_bus closed_reports` and
  `cargo test -p jetty-tray a_lost_bus` fail to compile (no `closed`, no `bus_closed`).
- [ ] Implement; `apps/tray` maps the two ends to the exit code in one pure function. Leave the server alone:
  `a_failed_end_is_restarted_at_once_within_the_budget` (`crates/jetty-server/src/helper.rs`) covers a non-zero exit.
- [ ] Amend ADR-0026. Run `cargo test -p jetty-dbus -p jetty-tray -p jetty-tray-app`. Commit:
  `fix(jetty-tray): the helper ends unsuccessfully when the bus ends` (`Refs #233`, `Refs #236`).

### Task 2: Notifications switched off and on live

- **Issue:** #233 (edge 2); #236 "Tracker" (ADR-0021's sentence).
- **Files:** Modify `crates/jetty-tray/src/service.rs`, `crates/jetty-tray/src/service/{follow,worker}.rs`,
  `crates/jetty-tray/src/policy.rs`, `docs/adr/0021-overview-tray-and-notifications.md`. Test:
  `crates/jetty-tray/src/service/tests.rs`, `policy.rs` (`tests`).
- **Requirement:** Switching notifications on shows nothing for what changed while they were off. After switching
  off, nothing Jetty showed stays on the desktop, a notification whose show was in flight included. After
  switching on again, a terminal's next notification stays up. A show decided while no notification client exists
  is settled as failed, never left in flight.
- **Tests** (`service/tests.rs`):
  - `switching_notifications_on_shows_nothing_for_changes_made_while_off`. State: a primed service switched off,
    then on; `prime_then` and `notifications_on_starts_the_client` build the parts. Adversarial: a status that
    changed and changed back while off; a terminal created while off, already in Needs you; a terminal in Needs
    you before and after; a `ServerMsg::TerminalNotification` that arrived while off.
  - `a_show_in_flight_at_switch_off_is_closed_and_the_next_one_stays`. State: a `notify` call held open by
    `Options::gate`, as in `a_notification_withdrawn_on_its_way_is_closed_when_it_arrives`. Adversarial: two shows
    in flight for one terminal; the gate released after the switch off, and after the switch on.
  - `shows_decided_without_a_client_doom_nothing_later`. State: `Options { notifier: false, .. }` with the setting
    on, then `(true, true)` on `Harness::enabled`. Its policy twin goes beside `a_failed_show_dooms_nothing_later`.
- [ ] Write the tests. `cargo test -p jetty-tray switching_notifications_on` fails with a notification shown for
  the change made while off.
- [ ] Implement: always feed the policy; on switch-off, take the worker's results before dropping it.
- [ ] Amend ADR-0021: the switch-on rule; and replace "`[tray] enabled` is read when the helper starts, so changing
  it needs a restart" with what `follow.rs` does.
- [ ] Run `cargo test -p jetty-tray`. Commit: `fix(jetty-tray): switching notifications on replays nothing` (`Refs #233`).

### Task 3: The notification server restarts

- **Issue:** #233 (edge 3).
- **Files:** Modify `crates/jetty-dbus/src/notifications.rs`, `crates/jetty-tray/src/{service,policy}.rs`,
  `crates/jetty-tray/src/service/worker.rs`. Test: `crates/jetty-dbus/src/notifications/tests.rs`,
  `crates/jetty-tray/src/service/tests.rs`, `crates/jetty-tray/tests/fake_bus.rs`.
- **Requirement:** When the owner of the notification service's name changes, the helper forgets every id the old
  owner issued, without closing them, and asks for capabilities again (it assumes markup until the answer, as at
  start). The change reaches the helper before any signal of the new owner.
- **Tests:**
  - `a_new_server_owner_is_reported_before_its_signals` (`notifications/tests.rs`). State: a fake notification
    server that is replaced; `fake_server` builds one, and `close_watcher` (`crates/jetty-dbus/src/sni/tests.rs`)
    shows how a peer is replaced. Adversarial: the owner leaves and none follows; a first server appearing after
    the client started; the same owner asking for its name again (no event); a click with id 1 from the new owner
    right after the change.
  - `a_restarted_notification_server_forgets_what_was_on_screen` (`service/tests.rs`). State: one notification on
    screen: `prime_then(&h, StatusView::NeedsYou)` then `Harness::next_note`, as in `click_reveals_with_the_token`.
    Adversarial: a click on the old id (no `ClientMsg::Reveal`); looking at the terminal (no `NoteCall::Close`);
    Clear All Notifications (closes nothing); a click waiting in `Early` across the change; a notification shown
    after the change with the same id is revealed by its click. The task lets `FakeNotifier`'s capabilities
    change mid-test (`Options::caps` is fixed today).
  - `a_stale_id_from_a_new_notification_server_reveals_nothing` (`tests/fake_bus.rs`). State: the service on the
    fake bus; `overview_notifies_and_a_click_reveals_through_the_bus` and `notification_server` build it.
- **Interfaces:** `NotificationEvent::ServerChanged` (Task 9 moves the type; the variant keeps its name).
- [ ] Write the tests. `cargo test -p jetty-dbus a_new_server_owner` fails to compile (no such variant). With the
  variant alone added, `cargo test -p jetty-tray a_restarted_notification_server` fails with a `Reveal`.
- [ ] Implement. Run `cargo test -p jetty-dbus -p jetty-tray`. Commit:
  `fix(jetty-tray): a restarted notification server's ids are forgotten` (`Fixes #233`).

### Task 4: Stable ids for submenus and separators

- **Issue:** #232.
- **Files:** Modify `crates/jetty-dbus/src/dbusmenu.rs`, `crates/jetty-tray/src/menu.rs`,
  `docs/adr/0021-overview-tray-and-notifications.md`. Test: `crates/jetty-dbus/src/dbusmenu/tests.rs`,
  `crates/jetty-dbus/src/sni/tests.rs`, `menu.rs` (`tests`).
- **Requirement:** Every menu item's id is the caller's; none is generated. An id is unique in the menu across
  kinds, and over the helper's life one id never names two kinds. A workspace's submenu id derives from its
  workspace id, in a range no terminal id and no fixed id can reach. The two fixed submenus and the three
  separators have reserved ids. A workspace whose id does not fit is left to the Overview, as a terminal's is.
- **Tests:**
  - `submenu_and_separator_ids_are_the_callers` (`dbusmenu/tests.rs`; it replaces
    `action_ids_are_the_callers_and_generated_ids_never_collide`). State: `sample()` and `bar`. Adversarial, added
    to `invalid_menus_are_refused`: one id on two kinds; id 0; an id above the cap. Added to
    `clicks_are_reported_for_enabled_actions_only`: a click on a submenu's or a separator's id reports nothing.
  - `no_id_changes_kind_when_the_menu_changes` (`menu.rs`). State: views from `two_workspaces`, `view` and `ws`;
    `ids_are_stable_across_rebuilds` and its `walk` collect action ids today. Adversarial pairs of menus: a
    workspace added; the first workspace removed; paused and resumed; "More in the Overview…" present
    (`menu_caps_long_lists` builds it); a workspace and a terminal with one number; a workspace id beyond the range.
- **Interfaces:** `MenuItem::Submenu { id, label, items }` and `MenuItem::Separator { id }`.
- [ ] Write the tests. `cargo test -p jetty-tray no_id_changes_kind` fails to compile (no `id` field).
- [ ] Implement. Update the ids asserted in `menu_layout_and_click` (`sni/tests.rs`). Amend ADR-0021's "Tray menu
  ids are stable" rule to cover every item.
- [ ] Run `cargo test -p jetty-dbus -p jetty-tray`. Commit:
  `fix(jetty-dbus): submenus and separators keep the caller's id` (`Fixes #232`).
- [ ] **Owner-run check**, on Plasma and on GNOME with the AppIndicator extension, once on `main` before this
  branch and once on it; record both in #132:
  1. Open the tray menu. Open a second workspace in a new window. Reopen the menu: each workspace is a submenu
     with its terminals, Hide Icon is a submenu with two entries, and there is one Pause Notifications.
  2. Choose Pause Notifications → For 1 Hour. Reopen: Resume Notifications is one plain entry, Hide Icon still
     opens, and no separator sits where Hide Icon was.
  3. Choose Resume Notifications. Reopen: one Pause Notifications submenu with two entries.
  4. Close the second workspace. Reopen: one workspace submenu, no empty or doubled entry.

### Task 5: The item serves an attention icon

- **Issue:** #234.
- **Files:** Modify `crates/jetty-dbus/src/sni.rs`, `crates/jetty-dbus/src/sni/objects.rs`,
  `docs/adr/0021-overview-tray-and-notifications.md`. Test: `crates/jetty-dbus/src/sni/tests.rs`.
- **Requirement:** `AttentionIconName` and `AttentionIconPixmap` hold what `IconName` and `IconPixmap` hold.
  `AttentionMovieName`, `OverlayIconName`, `IconThemePath` and `WindowId` are served as empty values of the
  specification's types. A `Get` on any of the six answers a value, `GetAll` lists them, the introspection data
  describes them, and a change of the icon emits `NewAttentionIcon` beside `NewIcon`.
- **Tests:** `the_attention_icon_is_the_normal_icon`. State: a started item that needs attention; `ready_watcher`,
  `model` and `get` build and read it, as in `sni_properties_follow_set`. Adversarial: a model with no icon
  pixmaps; the status going to `Active` and back; each of the six read alone;
  `introspection_describes_what_the_objects_answer` and `the_largest_accepted_pixmap_is_served` still hold with
  the icon bytes served twice.
- [ ] Take each property's D-Bus type from the `org.kde.StatusNotifierItem` interface description, not from
  memory (`WindowId` differs between drafts). Record the source in the ledger.
- [ ] Write the test. `cargo test -p jetty-dbus the_attention_icon` fails with `UnknownProperty`.
- [ ] Implement. If `the_largest_accepted_pixmap_is_served` now fails on a cap, do Task 8 first (a ruling).
- [ ] Run `cargo test -p jetty-dbus`. Commit: `fix(jetty-dbus): the tray item serves an attention icon` (`Fixes #234`).
- [ ] **Owner-run check** (record in #132): on GNOME with the AppIndicator extension, put one terminal in Needs
  you. The tray shows the Jetty icon with its badge, not a placeholder or a gap. End the need: the icon stays. On
  Plasma: the same, and an item kept in the tray's hidden part comes forward while a terminal needs you.

### Task 6: Spoofing characters in labels; the badge's size arithmetic

- **Issue:** #236 (the `clean` bullet; `badge_argb` in the exports bullet).
- **Files:** Modify `crates/jetty-tray/src/{policy,badge}.rs`. Test: the `tests` modules of `policy.rs`, `menu.rs`
  and `badge.rs`.
- **Requirement:** No bidi control (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069) and no zero-width
  character (U+200B to U+200D, U+2060, U+FEFF) reaches a notification summary, a body or a menu label. U+2028 and
  U+2029 become spaces, as line breaks do. The length cap counts what is left. `badge_argb` returns no badge for a
  side above the tray item's pixmap cap (128) and never overflows.
- **Tests:**
  - `spoofing_characters_never_reach_a_label_or_a_body`. State: `text_is_plain_capped_and_escaped` (`policy.rs`,
    with `program`) and `labels_are_cleaned_and_capped` (`menu.rs`, with `ws` and `term`) build such text.
    Adversarial: a title of only such characters (the label falls back as for an empty title); 60 visible
    characters with controls between them (none cut); a workspace name; a program's title used as the summary.
  - `a_huge_badge_side_gives_no_badge` (`badge.rs`). Adversarial: 0, 129, 32_768, `u32::MAX`.
- [ ] Write the tests. `cargo test -p jetty-tray spoofing_characters` fails with U+202E in a label;
  `cargo test -p jetty-tray a_huge_badge_side` fails with an overflow panic.
- [ ] Implement. Run `cargo test -p jetty-tray`. Commit:
  `fix(jetty-tray): bidi and zero-width characters never reach labels or bodies` (`Refs #236`).

### Task 7: The helper withdraws its notifications at exit

- **Issue:** #236 (the exit bullet).
- **Files:** Modify `crates/jetty-tray/src/service.rs`, `crates/jetty-tray/src/service/worker.rs`,
  `apps/tray/src/main.rs`. Test: `crates/jetty-tray/src/service/tests.rs`.
- **Requirement:** When the loop ends for any reason but a lost bus, every notification on screen is closed, and
  `run` returns only after the notification worker has made those calls or a deadline has passed (at most the 2 s
  of `FLUSH_WAIT`). After a lost bus it returns at once.
- **Tests:** `ending_closes_what_is_on_screen_before_returning`. State: one notification on screen (`prime_then`,
  `Harness::next_note`), then the server gone, as in `server_gone_ends_the_loop`. Adversarial: an end by
  `ServerMsg::WindowClosed`; a show held by `Options::gate` and never released (the loop still returns: the task
  makes the deadline an input so the test can shorten it); two terminals with notifications; a lost bus (no
  close calls).
- [ ] Write the test. `cargo test -p jetty-tray ending_closes` fails with no `NoteCall::Close`.
- [ ] Implement: the worker's thread handle is kept and waited for up to the deadline. Run `cargo test -p jetty-tray`.
  Commit: `fix(jetty-tray): notifications are withdrawn when the helper ends` (`Refs #236`).

### Task 8: `Value::Bytes` for byte arrays

- **Issue:** #236 (the byte-array bullet).
- **Files:** Modify `crates/jetty-dbus/src/{value,wire,message}.rs`, `crates/jetty-dbus/src/sni/objects.rs`.
  Test: `crates/jetty-dbus/tests/{vectors,randomized}.rs`, `crates/jetty-dbus/src/sni/tests.rs`.
- **Requirement:** An `ay` is one `Value::Bytes`. Decoding always yields it; the bytes on the wire do not change;
  it counts as one value against `MAX_VALUES`; its length is still checked against the bytes present and
  `MAX_ARRAY` before anything is allocated. The tray item's pixmaps use it. Caps keep their values.
- **Tests:** `ay_is_one_bytes_value`. State: find the existing `ay` cases with
  `grep -n "ay" crates/jetty-dbus/tests/vectors.rs crates/jetty-dbus/tests/randomized.rs`. Adversarial: an empty
  `ay`; `aay`; an `ay` in a variant and in `(iiay)`; a length above `MAX_ARRAY`; a length longer than the bytes
  present; the randomized round trip still returns what it encoded.
- [ ] Write the test. `cargo test -p jetty-dbus ay_is_one_bytes_value` fails to compile (no `Bytes`).
- [ ] Implement. Run `cargo test -p jetty-dbus -p jetty-tray`. Commit:
  `refactor(jetty-dbus): a byte array is one value` (`Refs #236`).

### Task 9: The tray's types live in `jetty-tray`

- **Issue:** #235 (the seam; not the standards' wording, not the gate).
- **Files:** Create `crates/jetty-tray/src/model.rs`. Modify
  `crates/jetty-tray/src/{ports,service,menu,dbus,services_check,lib}.rs`, `crates/jetty-tray/src/service/worker.rs`,
  `crates/jetty-dbus/src/{notifications,sni,lib}.rs`, `crates/jetty-dbus/src/sni/objects.rs`,
  `apps/tray/src/main.rs`. Test: the test modules beside each; `crates/jetty-tray/tests/fake_bus.rs`.
- **Requirement:** The ports, the service and the pure modules (`policy`, `menu`, `badge`) name no `jetty-dbus`
  type. The tray's model states its own pixel format (RGBA, row by row); `dbus.rs` alone converts to the item's
  format and to `jetty-dbus` types. `jetty-dbus` holds no product string: the app name, the icon names, the
  desktop entry, the item's id and title and the click label arrive as one input. Each desktop service's name,
  path and capability string is written once, in `jetty-dbus`, and the tray asks through its functions.
- **Tests:**
  - Two checks that print lines before the change and nothing after:
    `grep -n "jetty_dbus" crates/jetty-tray/src/{ports,menu,policy,badge,service}.rs crates/jetty-tray/src/service/*.rs`
    and `grep -n '"Jetty"\|"jetty\|"Show"' crates/jetty-dbus/src/*.rs crates/jetty-dbus/src/sni/objects.rs`.
  - `the_identity_given_is_what_the_server_sees`: extend `notify_sends_the_fields_and_returns_the_id`
    (`notifications/tests.rs`) and `sni_properties_follow_set` (`sni/tests.rs`). Adversarial: an identity whose
    strings all differ from Jetty's; a click reported with the given label counts, one reported as `Show` does not.
  - `the_model_converts_to_the_items_pixel_order` beside `dbus.rs`; `embedded_icons_decode_to_argb` (`apps/tray`)
    follows the conversion.
- **Interfaces:** `jetty_tray::{TrayModel, MenuEntry, TrayEvent, Notification, NotificationEvent}` in `model.rs`;
  `jetty_dbus::AppIdentity`.
- [ ] Run the two checks and keep their output. Write the tests and see them fail.
- [ ] Implement. Run both checks again: no lines. Run `cargo test -p jetty-dbus -p jetty-tray -p jetty-tray-app`.
  Commit: `refactor(jetty-tray): the tray's model and events are its own types` (`Refs #235`).

### Task 10: The end-to-end attach test moves to the server's tests

- **Issue:** #236 (the end-to-end test bullet).
- **Files:** Create `crates/jetty-server/tests/tray_attach.rs`. Modify `crates/jetty-tray/src/conn/tests.rs`,
  `crates/jetty-tray/Cargo.toml`, `Cargo.lock`.
- **Requirement:** The server's contract for a tray attach (it gets the Overview without asking and never a
  workspace; `Detach` makes the server hang up) is checked in the server's tests. `jetty-tray`'s dev-dependencies
  no longer name `jetty-server`, `jetty-pty`, `jetty-persist` or `jetty-core`. The tray keeps a test that it sends
  `Hello` then `Attach { to: Tray }`, against the scripted `fake_server`.
- **Tests:** `a_tray_attach_gets_the_overview_and_detach_hangs_up` (the new file). State: `TestServer::start`,
  `attach` and `attach_with(&server, AttachTo::Tray)` in `crates/jetty-server/tests/common/mod.rs`. Leave out what
  Task 0 found already checked. `connect_tray_sends_hello_then_attach` (`conn/tests.rs`): `fake_server` already
  returns what the client sent.
- [ ] Write the server test. It moves a check, so it passes at once: show it can fail by asserting that a
  `Workspace` arrives, then restore it.
- [ ] Delete `connect_tray_attaches_as_tray` with its `Server` and `window` helpers; remove the four dev-dependencies.
- [ ] Run `cargo test -p jetty-server --test tray_attach` and `cargo test -p jetty-tray`. Commit:
  `test(jetty-server): the tray attach contract is checked from the server's side` (`Refs #236`).

### Task 11: Small structure items

- **Issue:** #236 (exports; the proxy type; `Hints::save`; the two spinning tests; the `handshake.rs` bullet).
- **Files:** Modify `crates/jetty-tray/src/{lib,hints,ports,service,services_check}.rs`,
  `crates/jetty-dbus/src/conn/{handshake,threads,owners}.rs`,
  `crates/jetty-dbus/src/{auth,token,bus,notifications,dbusmenu}.rs`, `crates/jetty-dbus/src/sni/objects.rs`,
  `apps/tray/src/main.rs`.
- **Requirement:**
  - `jetty-tray` exports only what `apps/tray` and `crates/jetty-tray/tests/fake_bus.rs` use
    (`grep -n "jetty_tray::" apps/tray/src/main.rs crates/jetty-tray/tests/fake_bus.rs` lists it).
  - One type in `jetty-dbus` makes a call to a destination, interface, signature and body, decodes an `as` reply
    and builds the `InvalidArgs` reply. The copies go.
  - The hints are saved through a port the binary supplies, as the settings are. The file writer keeps its own
    temp-file-and-rename.
  - `Frame` and `read_frame` live with the reader that uses them. `MAX_LINE` is defined once. `valid_token`'s
    comment states its own rule (non-empty, printable ASCII, capped) and no longer claims the protocol's.
  - `wait_unowned` (`services_check.rs`) and the wait in
    `a_subscriber_that_joins_a_failing_owner_watch_still_gets_its_signals` (`conn/owners.rs`) block on a channel
    or a condition, with the same deadline.
- **Tests:** No behaviour changes. These pin each move: `capabilities_are_read`, `activatable_names_are_listed`,
  `wrong_arguments_and_unknown_methods_are_errors`, `a_tray_host_needs_a_watcher_with_a_registered_host`,
  `tokens_are_printable_ascii_and_capped`, and `service_check_hint_once` (it reads the hints file today: give it a
  fake store, and keep the file tests in `hints.rs`).
- [ ] One commit per bullet, each after `cargo test -p jetty-dbus -p jetty-tray -p jetty-tray-app`:
  `refactor(jetty-tray): export only what the helper uses`; `refactor(jetty-dbus): one proxy type for calls`;
  `refactor(jetty-tray): hints are saved through a port`; `refactor(jetty-dbus): the frame reader lives with its
  thread`; `test(jetty-dbus,jetty-tray): two waits block where they spun` (each `Refs #236`).

### Task 12: The gate lints the shipping configuration and runs the real-daemon suite

- **Issue:** #235 (the gate paragraph); #236 (the ignored suite).
- **Files:** Modify `scripts/check.sh` (unless Task 0 dropped it), `scripts/release-gate.sh`.
- **Requirement:** `scripts/check.sh` runs `cargo clippy -p jetty-dbus -p jetty-tray-app -- -D warnings` (no
  `--all-targets`, so `testing` is off). The release gate runs
  `cargo test -p jetty-dbus --test real_daemon -- --ignored` when `dbus-daemon` is on `PATH`, and prints a line
  saying the suite was skipped when it is not.
- [ ] Show the clippy line failing: add an unused item under `#[cfg(not(feature = "testing"))]` in `jetty-dbus`,
  see the new line fail while the old clippy line passes, then remove the item.
- [ ] Run the real-daemon suite once by hand and record its counts (Task 0's tree has seven such tests).
- [ ] Commit: `build: the gate lints the tray's shipping configuration` (`Fixes #235`, `Fixes #236`).

### Task 13: Closing

- [ ] `git tag backup/fix-tray-dbus-pre-rebase`, then `git -c rerere.enabled=false rebase main`.
- [ ] Re-read every file both sides changed (`git diff --name-only backup/fix-tray-dbus-pre-rebase...main` against
  this branch's files). Expect `scripts/check.sh`, `scripts/release-gate.sh`, `Cargo.lock` and ADR-0021.
- [ ] Rebuild, run `scripts/check.sh`, record the counts. `cargo tree -p jetty-server -e all | grep -c jetty-dbus` prints 0.
- [ ] File follow-up issues: the stale `DBUS_SESSION_BUS_ADDRESS` (say that a helper restarted without a bus says
  goodbye for the server's life); anything a ruling deferred.
- [ ] Comment on #119 and #120 that the bullets #236 names look implemented, with the code that shows it. Comment
  on #132 with the two owner-run checks still to run.
- [ ] Report the ledger, the gate counts, the issues this branch closes (#232 to #236) and the owner-run checks.
  Do not land. After the owner lands: `gh issue close <n> --comment "landed in <sha>"` for each issue (a `Fixes`
  line closes nothing until `main` is pushed).
